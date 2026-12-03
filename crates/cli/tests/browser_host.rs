//! End-to-end run of `worklens browser-host` against a private socket in a
//! temporary runtime directory (never the real `$XDG_RUNTIME_DIR/worklens`).
#![cfg(unix)]

use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixListener;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use worklens_core::browser_protocol::{
    IpcMessage, PROTOCOL, read_ipc_frame, read_native_frame, write_native_frame,
};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The host process; killed on drop, and by a watchdog after 30 s, so a
/// regression fails the test instead of hanging CI.
struct Host {
    child: Arc<Mutex<Child>>,
    done: Arc<AtomicBool>,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Host {
    fn wait(&self, within: Duration) -> ExitStatus {
        let end = Instant::now() + within;
        loop {
            if let Some(status) = self.child.lock().unwrap().try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < end, "the host did not exit");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn spawn(
    runtime: &std::path::Path,
) -> (
    Host,
    std::process::ChildStdin,
    std::process::ChildStdout,
    std::process::ChildStderr,
) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["browser-host", "--browser", "Zen", "--retry-ms", "20"])
        // A browser passes its origin or manifest path and extension id.
        .args(["chrome-extension://abcdef/", "worklens@example"])
        .env("WORKLENS_RUN_DIR", runtime)
        .env("WORKLENS_DATA_DIR", runtime.join("data"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let io = (
        child.stdin.take().unwrap(),
        child.stdout.take().unwrap(),
        child.stderr.take().unwrap(),
    );
    let host = Host {
        child: Arc::new(Mutex::new(child)),
        done: Arc::new(AtomicBool::new(false)),
    };
    let (child, done) = (host.child.clone(), host.done.clone());
    std::thread::spawn(move || {
        for _ in 0..300 {
            if done.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if let Ok(mut c) = child.lock() {
            let _ = c.kill();
        }
    });
    (host, io.0, io.1, io.2)
}

fn focus_frame(ts: i64) -> Vec<u8> {
    format!(
        r#"{{"type":"focus","profile":"Work","token":"{TOKEN}","url":"https://a.test/p?secret=1","title":"T","ts":{ts}}}"#
    )
    .into_bytes()
}

#[test]
fn answers_hello_with_the_app_absent_and_exits_when_stdin_closes() {
    let runtime = tempfile::tempdir().unwrap();
    let (host, mut stdin, mut stdout, mut stderr_pipe) = spawn(runtime.path());
    write_native_frame(
        &mut stdin,
        br#"{"type":"hello","profile":null,"token":null,"extVersion":"0.1.0"}"#,
    )
    .unwrap();
    let reply = read_native_frame(&mut stdout).unwrap().unwrap();
    assert_eq!(
        String::from_utf8(reply).unwrap(),
        format!(
            r#"{{"type":"hello","hostVersion":"{}","protocol":{PROTOCOL}}}"#,
            env!("CARGO_PKG_VERSION")
        )
    );
    write_native_frame(&mut stdin, b"garbage").unwrap();
    write_native_frame(&mut stdin, &focus_frame(1)).unwrap();
    drop(stdin);
    let mut rest = Vec::new();
    stdout.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty(), "nothing else on stdout");
    let mut stderr = String::new();
    stderr_pipe.read_to_string(&mut stderr).unwrap();
    assert!(host.wait(Duration::from_secs(10)).success());
    assert!(!stderr.contains(TOKEN), "token logged: {stderr}");
    assert!(!stderr.contains("secret=1"), "query logged: {stderr}");
    assert!(
        !stderr.contains("garbage"),
        "frame content logged: {stderr}"
    );
    assert!(stderr.contains("bad frame"), "{stderr}");
}

#[test]
fn flushes_the_buffer_in_order_after_the_app_appears() {
    let runtime = tempfile::tempdir().unwrap();
    let (host, mut stdin, _stdout, _stderr) = spawn(runtime.path());
    write_native_frame(&mut stdin, &focus_frame(1)).unwrap();
    write_native_frame(&mut stdin, &focus_frame(2)).unwrap();
    std::thread::sleep(Duration::from_millis(50));

    let dir = runtime.path().join("worklens");
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let listener = UnixListener::bind(dir.join("events.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut conn = loop {
        match listener.accept() {
            Ok((conn, _)) => break conn,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "the host never connected");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("{e}"),
        }
    };
    conn.set_nonblocking(false).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut next = || -> IpcMessage {
        serde_json::from_slice(&read_ipc_frame(&mut conn).unwrap().unwrap()).unwrap()
    };
    assert_eq!(
        next(),
        IpcMessage::HostHello {
            host_version: env!("CARGO_PKG_VERSION").into(),
            protocol: PROTOCOL,
            browser: "zen".into(),
            buffered: Some(2),
        }
    );
    for want in [1, 2] {
        assert!(matches!(next(), IpcMessage::Focus(f) if f.ts == want));
    }
    write_native_frame(&mut stdin, &focus_frame(3)).unwrap();
    assert!(matches!(next(), IpcMessage::Focus(f) if f.ts == 3));
    drop(stdin);
    assert!(host.wait(Duration::from_secs(10)).success());
}
