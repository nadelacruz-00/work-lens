//! `worklens doctor` as a process, against a private `dbus-daemon` and temp
//! dirs. Never the session bus, the real keyring or the real data dirs: every
//! path is injected, HOME/XDG variables point into the temp dir, and
//! `--offline` keeps the keystore out of it. The online path (keystore) is
//! covered by the unit tests with fakes.
#![cfg(target_os = "linux")]

use std::io::Read;
use std::path::Path;
use std::process::{Command, Output};

use worklens_platform_linux_gnome::testing::{FakeExtension, FakeOptions, PrivateBus};

const CANARY: &str = "sk-or-CANARY-5d0e77";

fn doctor(dir: &Path, bus: &str, extra: &[&str]) -> Output {
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    Command::new(env!("CARGO_BIN_EXE_worklens"))
        .arg("doctor")
        .args(["--home"])
        .arg(&home)
        .arg("--data-dir")
        .arg(dir.join("data"))
        .arg("--runtime-dir")
        .arg(dir.join("run"))
        .arg("--pair-file")
        .arg(dir.join("share/gnome-shell/worklens/pair"))
        .args(["--bus-address", bus])
        .args(extra)
        .env("HOME", &home)
        .env("XDG_DATA_HOME", dir.join("xdg-data"))
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("WORKLENS_TEST_CANARY", CANARY)
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

#[test]
fn offline_with_no_bus_and_nothing_installed_exits_zero_with_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let nowhere = format!("unix:path={}", dir.path().join("no-bus").display());
    let out = doctor(dir.path(), &nowhere, &["--offline"]);
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{text}{:?}", out.stderr);
    assert!(text.contains("warn extension:"), "{text}");
    assert!(text.contains("ok keystore: skipped"), "{text}");
    assert!(!text.contains("fail "), "{text}");
}

#[test]
fn a_bus_without_the_extension_is_only_a_warning_offline() {
    let Some(bus) = PrivateBus::start() else {
        assert!(
            std::env::var_os("CI").is_none(),
            "dbus-daemon is required in CI"
        );
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = doctor(dir.path(), bus.address(), &["--offline"]);
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("warn extension:"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paired_extension_a_good_pair_file_and_a_bundle() {
    let Some(bus) = PrivateBus::start() else {
        assert!(
            std::env::var_os("CI").is_none(),
            "dbus-daemon is required in CI"
        );
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let pair = dir.path().join("share/gnome-shell/worklens/pair");
    let _fake = FakeExtension::start(bus.address(), FakeOptions::new(&pair))
        .await
        .unwrap();
    let logs = dir.path().join("data/logs");
    std::fs::create_dir_all(&logs).unwrap();
    for day in 1..=9 {
        std::fs::write(logs.join(format!("worklens-2026-10-{day:02}.json")), "{}\n").unwrap();
    }
    let zip_path = dir.path().join("diag.zip");
    let address = bus.address().to_owned();
    let dir_path = dir.path().to_owned();
    let zip_arg = zip_path.clone();
    let out = tokio::task::spawn_blocking(move || {
        doctor(
            &dir_path,
            &address,
            &["--offline", "--bundle", zip_arg.to_str().unwrap()],
        )
    })
    .await
    .unwrap();
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{text}{:?}", out.stderr);
    assert!(text.contains("ok extension: paired"), "{text}");
    assert!(text.contains("ok pair-file: mode 0600"), "{text}");

    let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
    let mut names: Vec<String> = archive.file_names().map(str::to_owned).collect();
    names.sort();
    assert_eq!(names.len(), 7 + 3, "{names:?}");
    assert!(names.contains(&"logs/worklens-2026-10-09.json".to_owned()));
    assert!(!names.contains(&"logs/worklens-2026-10-02.json".to_owned()));
    let mut doctor_txt = String::new();
    archive
        .by_name("doctor.txt")
        .unwrap()
        .read_to_string(&mut doctor_txt)
        .unwrap();
    assert!(
        doctor_txt.starts_with("ok extension: paired"),
        "{doctor_txt}"
    );
    for i in 0..archive.len() {
        let mut data = Vec::new();
        archive.by_index(i).unwrap().read_to_end(&mut data).unwrap();
        assert!(!String::from_utf8_lossy(&data).contains(CANARY));
    }
}

#[test]
fn a_loose_pair_file_makes_doctor_exit_one() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let pair = dir.path().join("share/gnome-shell/worklens/pair");
    std::fs::create_dir_all(pair.parent().unwrap()).unwrap();
    std::fs::write(&pair, "token").unwrap();
    std::fs::set_permissions(&pair, std::fs::Permissions::from_mode(0o644)).unwrap();
    let nowhere = format!("unix:path={}", dir.path().join("no-bus").display());
    let out = doctor(dir.path(), &nowhere, &["--offline"]);
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(stdout(&out).contains("fail pair-file:"), "{}", stdout(&out));
}
