//! `worklens doctor` as a process, against a private `dbus-daemon` and temp
//! dirs. Never the session bus, the real keyring or the real data dirs: every
//! path is injected, HOME/XDG variables point into the temp dir, and
//! `--offline` keeps the keystore out of it. The online path (keystore) is
//! covered by the unit tests with fakes.
#![cfg(target_os = "linux")]

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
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
        .output()
        .unwrap()
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn write_pair(dir: &Path, mode: u32) -> std::path::PathBuf {
    let pair = dir.join("share/gnome-shell/worklens/pair");
    std::fs::create_dir_all(pair.parent().unwrap()).unwrap();
    std::fs::write(&pair, TOKEN).unwrap();
    std::fs::set_permissions(&pair, std::fs::Permissions::from_mode(mode)).unwrap();
    pair
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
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
async fn a_present_extension_is_never_paired_and_the_bundle_hides_user_content() {
    let Some(bus) = PrivateBus::start() else {
        assert!(
            std::env::var_os("CI").is_none(),
            "dbus-daemon is required in CI"
        );
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let pair = write_pair(dir.path(), 0o600);
    let fake = FakeExtension::start(bus.address(), FakeOptions::new(&pair))
        .await
        .unwrap();
    let logs = dir.path().join("data/logs");
    std::fs::create_dir_all(&logs).unwrap();
    for day in 1..=9 {
        std::fs::write(logs.join(format!("worklens-2026-10-{day:02}.json")), "{}\n").unwrap();
    }
    let db = dir.path().join("data/worklens.db");
    let store = worklens_core::store::Store::open(&db).unwrap();
    let saved = worklens_core::settings::AppSettings {
        never_include: vec![CANARY.to_owned()],
        ..Default::default()
    };
    worklens_core::settings::save(&store, &saved).unwrap();
    drop(store);
    let data_files = |d: &Path| {
        let mut v: Vec<_> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        v.sort();
        v
    };
    let before = data_files(&dir.path().join("data"));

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
    assert!(
        text.contains("ok extension: present, interface 2"),
        "{text}"
    );
    assert!(
        text.contains("ok pair-file: mode 0600, token well-formed"),
        "{text}"
    );
    assert_eq!(fake.count("Pair"), 0, "the doctor paired");
    assert_eq!(fake.count("GetInfo"), 1);
    assert_eq!(std::fs::read_to_string(&pair).unwrap(), TOKEN);
    assert_eq!(data_files(&dir.path().join("data")), before);

    let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
    let mut names: Vec<String> = archive
        .file_names()
        .map(|n| n.unwrap().into_owned())
        .collect();
    names.sort();
    assert_eq!(names.len(), 7 + 3, "{names:?}");
    assert!(names.contains(&"logs/worklens-2026-10-09.json".to_owned()));
    assert!(!names.contains(&"logs/worklens-2026-10-02.json".to_owned()));
    let mut settings = String::new();
    archive
        .by_name("settings.json")
        .unwrap()
        .read_to_string(&mut settings)
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&settings).unwrap();
    assert_eq!(v["neverIncludeCount"], 1, "{settings}");
    for i in 0..archive.len() {
        let mut data = Vec::new();
        archive.by_index(i).unwrap().read_to_end(&mut data).unwrap();
        assert!(!String::from_utf8_lossy(&data).contains(CANARY));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_pair_file_stays_missing_and_a_loose_one_stays_loose() {
    let Some(bus) = PrivateBus::start() else {
        assert!(
            std::env::var_os("CI").is_none(),
            "dbus-daemon is required in CI"
        );
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let pair = dir.path().join("share/gnome-shell/worklens/pair");
    let fake = FakeExtension::start(bus.address(), FakeOptions::new(&pair))
        .await
        .unwrap();
    let address = bus.address().to_owned();
    let dir_path = dir.path().to_owned();
    let out = tokio::task::spawn_blocking(move || doctor(&dir_path, &address, &["--offline"]))
        .await
        .unwrap();
    // Always --offline: tests never reach the real keyring.
    let text = stdout(&out);
    assert!(text.contains("warn pair-file:"), "{text}");
    assert!(!pair.exists(), "the doctor created the pair file");
    assert!(!pair.parent().unwrap().exists());
    assert_eq!(fake.count("Pair"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_loose_pair_file_with_a_valid_token_is_reported_not_fixed() {
    let Some(bus) = PrivateBus::start() else {
        assert!(
            std::env::var_os("CI").is_none(),
            "dbus-daemon is required in CI"
        );
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let pair = write_pair(dir.path(), 0o644);
    let fake = FakeExtension::start(bus.address(), FakeOptions::new(&pair))
        .await
        .unwrap();
    let address = bus.address().to_owned();
    let dir_path = dir.path().to_owned();
    let out = tokio::task::spawn_blocking(move || doctor(&dir_path, &address, &["--offline"]))
        .await
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(
        stdout(&out).contains("fail pair-file: mode 0644"),
        "{}",
        stdout(&out)
    );
    assert_eq!(mode(&pair), 0o644);
    assert_eq!(fake.count("Pair"), 0);
}

#[test]
fn offline_without_home_or_xdg_still_exits_zero() {
    let dir = tempfile::tempdir().unwrap();
    let nowhere = format!("unix:path={}", dir.path().join("no-bus").display());
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["doctor", "--offline", "--bus-address", &nowhere])
        .env_clear()
        .output()
        .unwrap();
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{text}{:?}", out.stderr);
    assert!(
        text.contains("warn browser-host: HOME is not set"),
        "{text}"
    );
}
