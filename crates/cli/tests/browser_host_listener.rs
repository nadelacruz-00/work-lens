//! The real `worklens browser-host` binary against the app's IPC listener,
//! in a temporary runtime directory (never the real run directory).
#![cfg(target_os = "linux")]

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use worklens_core::browser_protocol::{read_native_frame, write_native_frame};
use worklens_platform::ipc::{BrowserEvent, HostMessage, IpcEvent, IpcListener};

/// Killed on drop so a failing test leaves no process behind.
struct Host(Child);

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(runtime: &std::path::Path, browser: &str) -> Host {
    Host(
        Command::new(env!("CARGO_BIN_EXE_worklens"))
            .args(["browser-host", "--browser", browser, "--retry-ms", "20"])
            .env("WORKLENS_RUN_DIR", runtime)
            .env("WORKLENS_DATA_DIR", runtime.join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    )
}

fn send(host: &mut Host, json: &str) {
    write_native_frame(host.0.stdin.as_mut().unwrap(), json.as_bytes()).unwrap();
}

async fn event(inc: &mut worklens_platform::BoxStream<'static, IpcEvent>) -> IpcEvent {
    tokio::time::timeout(
        Duration::from_secs(15),
        std::future::poll_fn(|cx| inc.as_mut().poll_next(cx)),
    )
    .await
    .expect("timed out")
    .expect("stream ended")
}

/// The next focus/blur, skipping connection events.
async fn next(inc: &mut worklens_platform::BoxStream<'static, IpcEvent>) -> HostMessage {
    loop {
        if let IpcEvent::Message { message, .. } = event(inc).await {
            return message;
        }
    }
}

#[tokio::test]
async fn two_real_hosts_reach_the_listener_with_their_own_browser() {
    let rt = tempfile::tempdir().unwrap();
    let mut firefox = spawn(rt.path(), "firefox");
    // Sent while the app is absent: the host buffers it and flushes after
    // the listener appears.
    send(
        &mut firefox,
        r#"{"type":"focus","profile":"Work","token":"t","url":"https://a.test/x","title":"Doc","ts":1}"#,
    );
    std::thread::sleep(Duration::from_millis(100));
    let listener = IpcListener::bind(rt.path()).unwrap();
    let mut inc = listener.incoming();
    let mut brave = spawn(rt.path(), "brave");
    send(
        &mut brave,
        r#"{"type":"blur","profile":"P","token":"u","ts":2}"#,
    );

    let mut got = [next(&mut inc).await, next(&mut inc).await];
    got.sort_by_key(|m| m.host.browser.clone());
    assert_eq!(got[0].host.browser, "brave");
    assert!(matches!(&got[0].event, BrowserEvent::Blur(b) if b.ts == 2));
    assert_eq!(got[1].host.browser, "firefox");
    assert!(matches!(&got[1].event, BrowserEvent::Focus(f) if f.ts == 1));
    assert_eq!(
        got[1].host.protocol,
        worklens_core::browser_protocol::PROTOCOL
    );

    // A live event after the connection is up.
    send(
        &mut firefox,
        r#"{"type":"blur","profile":"Work","token":"t","ts":3}"#,
    );
    let m = next(&mut inc).await;
    assert_eq!(m.host.browser, "firefox");
    assert!(matches!(m.event, BrowserEvent::Blur(b) if b.ts == 3));
}

/// A host whose stdout (what the extension would receive) is read on a
/// thread into a channel.
fn spawn_with_stdout(
    runtime: &std::path::Path,
    browser: &str,
) -> (Host, tokio::sync::mpsc::UnboundedReceiver<String>) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["browser-host", "--browser", browser, "--retry-ms", "20"])
        .env("WORKLENS_RUN_DIR", runtime)
        .env("WORKLENS_DATA_DIR", runtime.join("data"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        while let Ok(Some(body)) = read_native_frame(&mut stdout) {
            if tx.send(String::from_utf8(body).unwrap()).is_err() {
                break;
            }
        }
    });
    (Host(child), rx)
}

async fn to_extension(rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>) -> String {
    tokio::time::timeout(Duration::from_secs(15), rx.recv())
        .await
        .expect("timed out waiting for the host's stdout")
        .expect("host stdout closed")
}

/// The fake extension's answer to a resync: its current tab, dated `ts`.
fn answer(host: &mut Host, ts: i64) {
    send(
        host,
        &format!(
            r#"{{"type":"focus","profile":"Work","token":"t","url":"https://a.test/doc","title":"Doc","ts":{ts}}}"#
        ),
    );
}

const RESYNC: &str = r#"{"type":"resync"}"#;

/// Listener -> real host process -> fake extension on the host's stdin and
/// stdout: the host resyncs the extension on every connect, forwards the
/// app's request_resync, and after the app restarts (listener dropped and
/// bound again) reconnects within a retry without any browser event.
#[tokio::test]
async fn resync_round_trips_through_a_real_host_and_survives_an_app_restart() {
    let rt = tempfile::tempdir().unwrap();
    let listener = IpcListener::bind(rt.path()).unwrap();
    let mut inc = listener.incoming();
    let (mut host, mut ext) = spawn_with_stdout(rt.path(), "firefox");

    let IpcEvent::Connected {
        conn,
        host: info,
        buffered,
    } = event(&mut inc).await
    else {
        panic!("expected Connected");
    };
    assert_eq!((info.browser.as_str(), buffered), ("firefox", 0));
    assert_eq!(to_extension(&mut ext).await, RESYNC, "resync on connect");
    answer(&mut host, 1);
    assert!(matches!(next(&mut inc).await.event, BrowserEvent::Focus(f) if f.ts == 1));

    // S6 on Start/Resume.
    listener.request_resync();
    assert_eq!(to_extension(&mut ext).await, RESYNC, "forwarded app resync");
    answer(&mut host, 2);
    let m = event(&mut inc).await;
    assert!(
        matches!(&m, IpcEvent::Message { conn: c, message } if *c == conn
            && matches!(&message.event, BrowserEvent::Focus(f) if f.ts == 2)),
        "{m:?}"
    );

    // The app restarts: no browser event in between.
    drop(inc);
    drop(listener);
    let listener = IpcListener::bind(rt.path()).unwrap();
    let mut inc = listener.incoming();
    assert!(
        matches!(event(&mut inc).await, IpcEvent::Connected { .. }),
        "reconnected without a browser event"
    );
    assert_eq!(
        to_extension(&mut ext).await,
        RESYNC,
        "resync after reconnect"
    );
    listener.request_resync();
    assert_eq!(to_extension(&mut ext).await, RESYNC);

    // The browser closes the port: the host exits and the app hears of it.
    drop(host.0.stdin.take());
    assert!(matches!(
        event(&mut inc).await,
        IpcEvent::Disconnected { .. }
    ));
}

#[tokio::test]
async fn a_reconnecting_host_says_how_many_buffered_messages_it_replays() {
    let rt = tempfile::tempdir().unwrap();
    let mut host = spawn(rt.path(), "zen");
    send(
        &mut host,
        r#"{"type":"blur","profile":"Work","token":"t","ts":1}"#,
    );
    send(
        &mut host,
        r#"{"type":"blur","profile":"Work","token":"t","ts":2}"#,
    );
    std::thread::sleep(Duration::from_millis(100));
    let listener = IpcListener::bind(rt.path()).unwrap();
    let mut inc = listener.incoming();
    assert!(matches!(
        event(&mut inc).await,
        IpcEvent::Connected { buffered: 2, .. }
    ));
    for ts in [1, 2] {
        assert!(matches!(next(&mut inc).await.event, BrowserEvent::Blur(b) if b.ts == ts));
    }
}
