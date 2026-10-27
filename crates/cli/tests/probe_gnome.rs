//! `worklens probe gnome` against the fake extension on a private
//! `dbus-daemon`. Never touches the session bus, the real pair file or the
//! real gnome-shell: the bus address and pair file are injected.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use worklens_platform_linux_gnome::testing::{FakeExtension, FakeFailure, FakeOptions, PrivateBus};

const FOCUS_A: &str = r#"{"wmClass":"org.example.Secret","title":"Client Merger Plan","pid":4242,"windowId":17,"hidden":false,"ts":1761200000000}"#;
const FOCUS_B: &str = r#"{"wmClass":"firefox","title":"Docs","pid":77,"windowId":18,"hidden":false,"ts":1761200001000}"#;
const FAKE_JPEG: &[u8] = b"\xff\xd8\xff\xe0fake-jpeg\xff\xd9";
const FOCUS_HIDDEN_APP: &str = r#"{"wmClass":null,"title":null,"pid":null,"windowId":null,"hidden":true,"hiddenReason":"app","ts":1761200002000}"#;
const FOCUS_NONE: &str =
    r#"{"wmClass":null,"title":null,"pid":null,"windowId":null,"hidden":false,"ts":1761200003000}"#;

struct Env {
    bus: PrivateBus,
    dir: tempfile::TempDir,
    fake: FakeExtension,
}

impl Env {
    async fn start() -> Option<Self> {
        let Some(bus) = PrivateBus::start() else {
            eprintln!("SKIPPED: dbus-daemon is not installed, so this probe test did not run");
            assert!(
                std::env::var_os("CI").is_none(),
                "dbus-daemon is required in CI"
            );
            return None;
        };
        let dir = tempfile::tempdir().unwrap();
        let pair = dir.path().join("share/gnome-shell/worklens/pair");
        let fake = FakeExtension::start(bus.address(), FakeOptions::new(pair))
            .await
            .unwrap();
        Some(Self { bus, dir, fake })
    }

    fn out(&self) -> PathBuf {
        self.dir.path().join("frames")
    }

    fn command(&self, extra: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_worklens"));
        cmd.args(["probe", "gnome", "--out"])
            .arg(self.out())
            .arg("--bus-address")
            .arg(self.bus.address())
            .arg("--pair-file")
            .arg(self.dir.path().join("share/gnome-shell/worklens/pair"))
            .args(extra)
            .env_remove("XDG_RUNTIME_DIR")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }

    /// Waits until the probe has paired.
    async fn paired(&self) {
        for _ in 0..100 {
            if self.fake.bound_sender().is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the probe never paired");
    }
}

fn sleep(ms: u64) -> tokio::time::Sleep {
    tokio::time::sleep(Duration::from_millis(ms))
}

/// `key=value` pairs of the summary line (the first line starting `frames=`).
fn summary(stdout: &str) -> Vec<(String, String)> {
    let line = stdout
        .lines()
        .find(|l| l.starts_with("frames="))
        .expect("a summary line");
    line.split(' ')
        .map(|kv| {
            let (k, v) = kv.split_once('=').expect("key=value");
            (k.to_owned(), v.to_owned())
        })
        .collect()
}

fn get<'a>(pairs: &'a [(String, String)], key: &str) -> &'a str {
    &pairs.iter().find(|(k, _)| k == key).unwrap().1
}

fn frame_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    files
}

#[tokio::test(flavor = "multi_thread")]
async fn focus_changes_are_captured_after_the_delay_and_summarised() {
    let Some(env) = Env::start().await else {
        return;
    };
    let child = env
        .command(&[
            "--duration-ms",
            "3000",
            "--focus-delay-ms",
            "100",
            "--interval-ms",
            "30000",
        ])
        .spawn()
        .unwrap();
    env.paired().await;
    env.fake.emit("FocusChanged", Some(FOCUS_A)).await.unwrap();
    sleep(800).await;
    // The probe captures the window its last focus event named.
    assert_eq!(env.fake.last_capture_window(), Some(17));
    env.fake.emit("FocusChanged", Some(FOCUS_B)).await.unwrap();
    let out = child.wait_with_output().await.unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(env.fake.last_capture_window(), Some(18));

    let stdout = String::from_utf8(out.stdout).unwrap();
    let pairs = summary(&stdout);
    let keys: Vec<_> = pairs.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        [
            "frames",
            "capture_ms_p50",
            "capture_ms_p95",
            "errors",
            "gone"
        ]
    );
    assert_eq!(get(&pairs, "frames"), "2");
    assert_eq!(get(&pairs, "errors"), "0");
    assert_eq!(get(&pairs, "gone"), "0");
    assert_eq!(stdout.lines().count(), 1, "no error lines: {stdout}");
    assert_eq!(env.fake.count("CaptureWindow"), 2);

    assert_eq!(
        std::fs::metadata(env.out()).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let files = frame_files(&env.out());
    assert_eq!(files.len(), 2);
    for f in &files {
        assert_eq!(std::fs::read(f).unwrap(), FAKE_JPEG);
        assert_eq!(
            std::fs::metadata(f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let name = f.file_name().unwrap().to_str().unwrap().to_lowercase();
        assert!(name.ends_with(".jpg"), "{name}");
        assert!(
            !name.contains("secret") && !name.contains("merger") && !name.contains("docs"),
            "titles and classes must not reach file names: {name}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_burst_of_focus_changes_is_captured_once_after_the_last() {
    let Some(env) = Env::start().await else {
        return;
    };
    let child = env
        .command(&[
            "--duration-ms",
            "2500",
            "--focus-delay-ms",
            "500",
            "--interval-ms",
            "30000",
        ])
        .spawn()
        .unwrap();
    env.paired().await;
    env.fake.emit("FocusChanged", Some(FOCUS_A)).await.unwrap();
    sleep(200).await;
    env.fake.emit("FocusChanged", Some(FOCUS_B)).await.unwrap();
    let out = child.wait_with_output().await.unwrap();
    let pairs = summary(&String::from_utf8(out.stdout).unwrap());
    assert_eq!(get(&pairs, "frames"), "1");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_periodic_interval_captures_without_focus_changes() {
    let Some(env) = Env::start().await else {
        return;
    };
    let child = env
        .command(&[
            "--duration-ms",
            "2200",
            "--focus-delay-ms",
            "100",
            "--interval-ms",
            "400",
        ])
        .spawn()
        .unwrap();
    let out = child.wait_with_output().await.unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let pairs = summary(&stdout);
    let frames: usize = get(&pairs, "frames").parse().unwrap();
    assert!(frames >= 3, "{stdout}");
    assert_eq!(frame_files(&env.out()).len(), frames);
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_are_counted_by_kind_and_zero_frames_report_zero_percentiles() {
    let Some(env) = Env::start().await else {
        return;
    };
    env.fake.fail_next("CaptureWindow", FakeFailure::NoCapture);
    let child = env
        .command(&[
            "--duration-ms",
            "1500",
            "--focus-delay-ms",
            "100",
            "--interval-ms",
            "30000",
        ])
        .spawn()
        .unwrap();
    env.paired().await;
    env.fake.emit("FocusChanged", Some(FOCUS_A)).await.unwrap();
    let out = child.wait_with_output().await.unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "frames=0 capture_ms_p50=0 capture_ms_p95=0 errors=1 gone=0",
            "error.Hidden=1"
        ],
        "{stdout}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_extension_disappearing_is_counted_as_gone() {
    let Some(env) = Env::start().await else {
        return;
    };
    let child = env
        .command(&[
            "--duration-ms",
            "1500",
            "--focus-delay-ms",
            "100",
            "--interval-ms",
            "30000",
        ])
        .spawn()
        .unwrap();
    env.paired().await;
    env.fake.release_name().await.unwrap();
    let out = child.wait_with_output().await.unwrap();
    let pairs = summary(&String::from_utf8(out.stdout).unwrap());
    assert_eq!(get(&pairs, "gone"), "1");
}

#[test]
fn without_xdg_runtime_dir_and_out_it_exits_2() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["probe", "gnome", "--minutes", "1"])
        .env_remove("XDG_RUNTIME_DIR")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.contains("XDG_RUNTIME_DIR") && err.contains("--out"),
        "{err}"
    );
}

#[test]
fn zero_run_times_are_rejected_with_exit_2() {
    for args in [["--minutes", "0"], ["--duration-ms", "0"]] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_worklens"))
            .args(["probe", "gnome", "--out", "/nonexistent-worklens-probe"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(!Path::new("/nonexistent-worklens-probe").exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_frame_writes_are_counted_and_the_summary_is_still_printed() {
    let Some(env) = Env::start().await else {
        return;
    };
    // A read-only (0500) output directory: every write fails. Skipped when
    // running as root, which ignores directory modes.
    std::fs::create_dir(env.out()).unwrap();
    std::fs::set_permissions(env.out(), std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::File::create(env.out().join("probe")).is_ok() {
        return;
    }
    let child = env
        .command(&[
            "--duration-ms",
            "4000",
            "--focus-delay-ms",
            "50",
            "--interval-ms",
            "30000",
        ])
        .spawn()
        .unwrap();
    env.paired().await;
    for focus in [FOCUS_A, FOCUS_B, FOCUS_A, FOCUS_B] {
        env.fake.emit("FocusChanged", Some(focus)).await.unwrap();
        sleep(300).await;
    }
    let out = child.wait_with_output().await.unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "frames=0 capture_ms_p50=0 capture_ms_p95=0 errors=3 gone=0",
            "error.Write=3"
        ],
        "stopped after the third failure: {stdout}"
    );
    std::fs::set_permissions(env.out(), std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// A run of `ms` milliseconds with focus captures after 50 ms.
fn quick(ms: &str) -> Vec<&str> {
    vec![
        "--duration-ms",
        ms,
        "--focus-delay-ms",
        "50",
        "--interval-ms",
        "30000",
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn capture_flags_reach_the_extension() {
    let Some(env) = Env::start().await else {
        return;
    };
    let mut args = quick("1500");
    args.extend(["--include-cursor", "--scale", "100", "--quality", "95"]);
    let child = env.command(&args).spawn().unwrap();
    env.paired().await;
    env.fake.emit("FocusChanged", Some(FOCUS_A)).await.unwrap();
    let out = child.wait_with_output().await.unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(env.fake.last_capture_args(), Some((true, 100, 95)));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_capture_flags_the_defaults_are_used() {
    let Some(env) = Env::start().await else {
        return;
    };
    let child = env.command(&quick("1000")).spawn().unwrap();
    env.paired().await;
    env.fake.emit("FocusChanged", Some(FOCUS_A)).await.unwrap();
    let out = child.wait_with_output().await.unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(env.fake.last_capture_args(), Some((false, 60, 70)));
}

#[test]
fn out_of_range_scale_or_quality_is_rejected_with_exit_2() {
    for (flag, value) in [
        ("--scale", "9"),
        ("--scale", "101"),
        ("--quality", "29"),
        ("--quality", "96"),
    ] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_worklens"))
            .args(["probe", "gnome", "--out", "/nonexistent-worklens-probe"])
            .args(["--minutes", "1", flag, value])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{flag} {value}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(
            err.contains(&format!("invalid value '{value}' for '{flag}")),
            "{err}"
        );
        assert!(!Path::new("/nonexistent-worklens-probe").exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pick_prints_the_picked_class_and_the_run_goes_on() {
    let Some(env) = Env::start().await else {
        return;
    };
    let mut args = quick("1500");
    args.push("--pick");
    let child = env.command(&args).spawn().unwrap();
    env.paired().await;
    env.fake.emit("FocusChanged", Some(FOCUS_A)).await.unwrap();
    let out = child.wait_with_output().await.unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.lines().any(|l| l == "pick org.example.Picked"),
        "{stdout}"
    );
    assert_eq!(env.fake.count("PickWindow"), 1);
    assert_eq!(get(&summary(&stdout), "frames"), "1", "{stdout}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_pick_prints_its_error_kind() {
    let Some(env) = Env::start().await else {
        return;
    };
    env.fake.fail_next("PickWindow", FakeFailure::Timeout);
    let mut args = quick("800");
    args.push("--pick");
    let out = env
        .command(&args)
        .spawn()
        .unwrap()
        .wait_with_output()
        .await
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.lines().any(|l| l == "pick error Timeout"),
        "{stdout}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn status_sets_the_tray_once_at_start() {
    let Some(env) = Env::start().await else {
        return;
    };
    let mut args = quick("800");
    args.extend(["--status", "paused", "--label", "Deep work"]);
    let out = env
        .command(&args)
        .spawn()
        .unwrap()
        .wait_with_output()
        .await
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        env.fake.last_status(),
        Some(("paused".to_owned(), "Deep work".to_owned()))
    );
    assert_eq!(env.fake.count("SetStatus"), 1);

    let mut args = quick("500");
    args.extend(["--status", "degraded"]);
    let out = env
        .command(&args)
        .spawn()
        .unwrap()
        .wait_with_output()
        .await
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        env.fake.last_status(),
        Some(("degraded".to_owned(), String::new()))
    );
}

#[test]
fn an_unknown_status_is_rejected_with_exit_2() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["probe", "gnome", "--out", "/nonexistent-worklens-probe"])
        .args(["--minutes", "1", "--status", "busy"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("invalid value 'busy' for '--status"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn print_events_prints_kinds_only() {
    let Some(env) = Env::start().await else {
        return;
    };
    let mut args = quick("1500");
    args.push("--print-events");
    let child = env.command(&args).spawn().unwrap();
    env.paired().await;
    for focus in [FOCUS_A, FOCUS_HIDDEN_APP, FOCUS_NONE] {
        env.fake.emit("FocusChanged", Some(focus)).await.unwrap();
    }
    env.fake.emit("Locked", None).await.unwrap();
    env.fake.emit("MenuAction", Some("quit")).await.unwrap();
    let out = child.wait_with_output().await.unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    let lines: Vec<_> = stdout
        .lines()
        .filter(|l| !l.starts_with("frames="))
        .collect();
    for expected in [
        "event Link Paired",
        "event Session Unlocked",
        "event Session Active",
        "event Focus hidden=false",
        "event Focus hidden=true reason=app",
        "event Focus none",
        "event Session Locked",
        "tray Quit",
    ] {
        assert!(
            lines.contains(&expected),
            "missing {expected:?} in {stdout}"
        );
    }
    for output in [&stdout, &stderr] {
        for secret in ["Secret", "Merger", "Client", "4242", "org.example"] {
            assert!(
                !output.contains(secret),
                "identity leaked ({secret}): {output}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sigint_prints_the_summary_and_exits_130() {
    let Some(env) = Env::start().await else {
        return;
    };
    let child = env.command(&quick("30000")).spawn().unwrap();
    env.paired().await;
    env.fake.emit("FocusChanged", Some(FOCUS_A)).await.unwrap();
    sleep(400).await;
    let pid = child.id().unwrap().to_string();
    let killed = std::process::Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .unwrap();
    assert!(killed.success());
    let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .expect("the probe stops on SIGINT")
        .unwrap();
    assert_eq!(out.status.code(), Some(130), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(get(&summary(&stdout), "frames"), "1", "{stdout}");
}

#[test]
fn a_bad_bus_address_names_that_bus_not_the_session_bus() {
    let t = tempfile::tempdir().unwrap();
    let address = format!("unix:path={}", t.path().join("no-bus").display());
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["probe", "gnome", "--duration-ms", "500", "--out"])
        .arg(t.path().join("frames"))
        .args(["--bus-address", &address, "--pair-file"])
        .arg(t.path().join("pair"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(!err.contains("session bus"), "{err}");
    assert!(err.contains(&address), "{err}");
}
