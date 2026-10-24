//! The real `worklens browser-host` binary against the app's IPC listener,
//! in a temporary runtime directory (never the real `$XDG_RUNTIME_DIR`).
#![cfg(target_os = "linux")]

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use worklens_core::browser_protocol::write_native_frame;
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
            .env("XDG_RUNTIME_DIR", runtime)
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
