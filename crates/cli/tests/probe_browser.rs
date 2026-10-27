//! `worklens probe browser` with the real `browser-host` as the fake writer,
//! in temporary runtime directories (never the real `$XDG_RUNTIME_DIR`).
#![cfg(target_os = "linux")]

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use worklens_core::browser_protocol::write_native_frame;

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn probe(runtime: &std::path::Path, extra: &[&str]) -> Proc {
    Proc(
        Command::new(env!("CARGO_BIN_EXE_worklens"))
            .args(["probe", "browser", "--runtime-dir"])
            .arg(runtime)
            .args(extra)
            .env_remove("XDG_RUNTIME_DIR")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}

fn wait_for_socket(runtime: &std::path::Path) {
    let sock = worklens_core::browser_protocol::socket_path(runtime);
    for _ in 0..500 {
        if sock.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the probe never bound its socket");
}

#[test]
fn messages_from_a_real_host_print_one_line_each_and_a_summary_without_identity() {
    let rt = tempfile::tempdir().unwrap();
    let mut p = probe(rt.path(), &["--duration-ms", "3000"]);
    wait_for_socket(rt.path());
    let mut host = Proc(
        Command::new(env!("CARGO_BIN_EXE_worklens"))
            .args(["browser-host", "--browser", "zen", "--retry-ms", "20"])
            .env("XDG_RUNTIME_DIR", rt.path())
            .env("XDG_DATA_HOME", rt.path().join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdin = host.0.stdin.as_mut().unwrap();
    let ts = now_ms();
    let focus = format!(
        r#"{{"type":"focus","profile":"Secret Profile","token":"tok-secret","url":"https://secret.example/x?q=1","title":"Merger Plan","ts":{ts}}}"#
    );
    write_native_frame(stdin, focus.as_bytes()).unwrap();
    let blur = format!(
        r#"{{"type":"blur","profile":"Secret Profile","token":"tok-secret","ts":{}}}"#,
        ts + 1
    );
    write_native_frame(stdin, blur.as_bytes()).unwrap();

    let mut out = String::new();
    p.0.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    let status = p.0.wait().unwrap();
    assert!(status.success(), "{status:?} {out}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(lines[0].starts_with("host_ts_minus_ext_ts="), "{out}");
    assert!(lines[0].ends_with(" kind=focus browser=zen"), "{out}");
    assert!(lines[1].ends_with(" kind=blur browser=zen"), "{out}");
    assert!(
        lines[2].starts_with("messages=2 replayed=0 latency_ms_p50="),
        "{out}"
    );
    assert!(lines[2].contains(" latency_ms_p95="), "{out}");
    for secret in ["Secret", "secret", "Merger", "tok-", "example"] {
        assert!(!out.contains(secret), "{out}");
    }
    // The probe removed its own socket on exit.
    assert!(!worklens_core::browser_protocol::socket_path(rt.path()).exists());
}

#[test]
fn an_empty_run_prints_a_zero_summary() {
    let rt = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["probe", "browser", "--duration-ms", "200", "--runtime-dir"])
        .arg(rt.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "messages=0 replayed=0 latency_ms_p50=0 latency_ms_p95=0\n"
    );
}

#[tokio::test]
async fn another_instance_owning_the_socket_is_left_alone_and_the_probe_says_so() {
    let rt = tempfile::tempdir().unwrap();
    let listener = worklens_platform::ipc::IpcListener::bind(rt.path()).unwrap();
    let sock = worklens_core::browser_protocol::socket_path(rt.path());
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["probe", "browser", "--duration-ms", "200", "--runtime-dir"])
        .arg(rt.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("another WorkLens instance"), "{err}");
    assert!(out.stdout.is_empty());
    assert!(sock.exists(), "the owner's socket must survive");
    // Still ours: a client can connect.
    std::os::unix::net::UnixStream::connect(&sock).unwrap();
    drop(listener);
}

#[test]
fn without_a_runtime_dir_it_exits_2_and_names_the_flag() {
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["probe", "browser", "--seconds", "1"])
        .env_remove("XDG_RUNTIME_DIR")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("XDG_RUNTIME_DIR")
    );
}

#[test]
fn a_closed_stdout_does_not_panic_the_probe() {
    let rt = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["probe", "browser", "--duration-ms", "300", "--runtime-dir"])
        .arg(rt.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let status = child.wait().unwrap();
    assert!(!err.contains("panicked"), "{err}");
    assert!(status.success(), "{status:?} {err}");
}

/// Events a host buffered before the probe started are replayed when it
/// connects: counted as `replayed`, not as latencies.
#[test]
fn events_buffered_before_the_probe_are_replayed_not_measured() {
    use std::io::BufRead;
    let rt = tempfile::tempdir().unwrap();
    let mut host = Proc(
        Command::new(env!("CARGO_BIN_EXE_worklens"))
            .args(["browser-host", "--browser", "zen", "--retry-ms", "20"])
            .env("XDG_RUNTIME_DIR", rt.path())
            .env("XDG_DATA_HOME", rt.path().join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdin = host.0.stdin.as_mut().unwrap();
    let old = format!(
        r#"{{"type":"blur","profile":"Work","token":"t","ts":{}}}"#,
        now_ms() - 60_000
    );
    write_native_frame(stdin, old.as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(100));

    let mut p = probe(rt.path(), &["--duration-ms", "3000"]);
    let stderr = std::io::BufReader::new(p.0.stderr.take().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in stderr.lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let connected = loop {
        let line = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the probe never saw the host connect");
        if line.starts_with("worklens: host connected:") {
            break line;
        }
    };
    assert!(connected.contains("browser=zen replaying=1"), "{connected}");
    let live = format!(
        r#"{{"type":"focus","profile":"Work","token":"t","url":null,"title":null,"ts":{}}}"#,
        now_ms()
    );
    write_native_frame(host.0.stdin.as_mut().unwrap(), live.as_bytes()).unwrap();

    let mut out = String::new();
    p.0.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    assert!(p.0.wait().unwrap().success(), "{out}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert_eq!(lines[0], "replayed kind=blur browser=zen");
    assert!(lines[1].ends_with(" kind=focus browser=zen"), "{out}");
    assert!(lines[2].starts_with("messages=1 replayed=1 "), "{out}");
    // The live latency is small, not the minute the blur waited.
    let p95: i64 = lines[2]
        .rsplit("latency_ms_p95=")
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(p95 < 10_000, "{out}");
}
