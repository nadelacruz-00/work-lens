//! `worklens doctor` as a process, against temp dirs. Never the real
//! keychain or the real data dirs: every path is injected, HOME and the
//! `WORKLENS_*` variables point into the temp dir, and `--offline` keeps the
//! keystore out of it. The online path (keystore) is covered by the unit
//! tests with fakes.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Output};

const CANARY: &str = "sk-or-CANARY-5d0e77";

fn doctor(dir: &Path, extra: &[&str]) -> Output {
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    Command::new(env!("CARGO_BIN_EXE_worklens"))
        .arg("doctor")
        .args(["--home"])
        .arg(&home)
        .arg("--data-dir")
        .arg(dir.join("data"))
        .arg("--run-dir")
        .arg(dir.join("run"))
        .args(extra)
        .env("HOME", &home)
        .env("WORKLENS_DATA_DIR", dir.join("env-data"))
        .env("WORKLENS_RUN_DIR", dir.join("run"))
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

#[test]
fn offline_with_nothing_installed_exits_zero_with_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let out = doctor(dir.path(), &["--offline"]);
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{text}{:?}", out.stderr);
    assert!(text.contains("ok keystore: skipped"), "{text}");
    assert!(text.contains("warn ipc-socket:"), "{text}");
    assert!(!text.contains("fail "), "{text}");
    assert_eq!(text.lines().count(), 6, "{text}");
    assert!(text.contains(" accessibility: "), "{text}");
}

#[test]
fn the_bundle_hides_user_content_and_the_data_dir_is_untouched() {
    let dir = tempfile::tempdir().unwrap();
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
    let out = doctor(
        dir.path(),
        &["--offline", "--bundle", zip_path.to_str().unwrap()],
    );
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{text}{:?}", out.stderr);
    assert!(text.contains("ok database: schema"), "{text}");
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

#[test]
fn offline_without_home_still_exits_zero() {
    let out = Command::new(env!("CARGO_BIN_EXE_worklens"))
        .args(["doctor", "--offline"])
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
