//! End-to-end run of `worklens browser-host` against a private socket in a
//! temporary runtime directory (never the real `$XDG_RUNTIME_DIR/worklens`).
#![cfg(unix)]

use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixListener;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use worklens_core::browser_protocol::{
    IpcMessage, PROTOCOL, read_ipc_frame, read_native_frame, write_native_frame,
};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn spawn(runtime: &std::path::Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["browser-host", "--browser", "Zen", "--retry-ms", "20"])
        // A browser passes its origin or manifest path and extension id.
        .args(["chrome-extension://abcdef/", "worklens@example"])
        .env("XDG_RUNTIME_DIR", runtime)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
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
    let mut child = spawn(runtime.path());
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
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
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert!(child.wait().unwrap().success());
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
    let mut child = spawn(runtime.path());
    let mut stdin = child.stdin.take().unwrap();
    write_native_frame(&mut stdin, &focus_frame(1)).unwrap();
    write_native_frame(&mut stdin, &focus_frame(2)).unwrap();
    std::thread::sleep(Duration::from_millis(50));

    let dir = runtime.path().join("worklens");
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let listener = UnixListener::bind(dir.join("events.sock")).unwrap();
    let (mut conn, _) = listener.accept().unwrap();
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
            browser: "zen".into()
        }
    );
    for want in [1, 2] {
        assert!(matches!(next(), IpcMessage::Focus(f) if f.ts == want));
    }
    write_native_frame(&mut stdin, &focus_frame(3)).unwrap();
    assert!(matches!(next(), IpcMessage::Focus(f) if f.ts == 3));
    drop(stdin);
    assert!(child.wait().unwrap().success());
}
