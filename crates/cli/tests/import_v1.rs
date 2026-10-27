use std::path::Path;
use std::process::{Command, Output};

const V1: &str = "
CREATE TABLE sessions (id INTEGER PRIMARY KEY AUTOINCREMENT, started_at TEXT NOT NULL, ended_at TEXT NULL,
  status TEXT NOT NULL, frame_count INTEGER NOT NULL DEFAULT 0, skipped_frame_count INTEGER NOT NULL DEFAULT 0,
  paused_seconds REAL NOT NULL DEFAULT 0, overview TEXT NULL, cost_usd REAL NULL, model TEXT NULL, summary_error TEXT NULL);
CREATE TABLE frames (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id INTEGER NOT NULL, captured_at TEXT NOT NULL,
  sequence INTEGER NOT NULL, file_name TEXT NOT NULL, process_name TEXT NOT NULL DEFAULT '',
  window_title TEXT NOT NULL DEFAULT '', monitor_device TEXT NOT NULL DEFAULT '', width INTEGER NOT NULL DEFAULT 0,
  height INTEGER NOT NULL DEFAULT 0, hash INTEGER NOT NULL DEFAULT 0);
CREATE TABLE timeline (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id INTEGER NOT NULL, started_at TEXT NOT NULL,
  ended_at TEXT NOT NULL, title TEXT NOT NULL, category TEXT NOT NULL DEFAULT 'Work', apps TEXT NOT NULL DEFAULT '',
  details TEXT NOT NULL DEFAULT '', confidence REAL NULL);
INSERT INTO sessions (id, started_at, ended_at, status) VALUES (1, '2026-03-02T09:00:00.000+01:00', '2026-03-02T10:00:00.000+01:00', 'Completed');
INSERT INTO timeline (session_id, started_at, ended_at, title) VALUES (1, '2026-03-02T09:00:00.000+01:00', '2026-03-02T09:30:00.000+01:00', 'Secret Client Call');
";

fn make_db(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("worklens.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(V1)
        .unwrap();
    path
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_worklens"))
        .arg("import-v1")
        .args(args)
        .output()
        .unwrap()
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn raw_export_outside_private_exits_2_naming_fixtures_private() {
    let tmp = tempfile::tempdir().unwrap();
    let db = make_db(tmp.path());
    let out = tmp.path().join("day.json");
    let o = run(&["--db", s(&db), "--session", "1", "--out", s(&out)]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("fixtures/private/"));
    assert!(!out.exists());
}

#[test]
fn private_check_is_on_directory_names_not_the_file_name() {
    let tmp = tempfile::tempdir().unwrap();
    let db = make_db(tmp.path());
    // A file called `private` in a normal directory is not a private directory.
    let out = tmp.path().join("private");
    assert_eq!(
        run(&["--db", s(&db), "--session", "1", "--out", s(&out)])
            .status
            .code(),
        Some(2)
    );
    // `..` cannot smuggle a path out of a private directory.
    std::fs::create_dir_all(tmp.path().join("fixtures/private")).ok();
    std::fs::remove_file(&out).ok();
    let sneaky = tmp.path().join("fixtures/private/../day.json");
    assert_eq!(
        run(&["--db", s(&db), "--session", "1", "--out", s(&sneaky)])
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn ancestor_named_private_is_not_enough() {
    // Simulates macOS, where temp dirs canonicalise to `/private/var/...`:
    // only an immediate parent of `fixtures/private` counts.
    let tmp = tempfile::tempdir().unwrap();
    let db = make_db(tmp.path());
    for rel in [
        "private/var/folders/day.json",
        "private/day.json",
        "fixtures/private/nested/day.json",
        "other/private/day.json",
    ] {
        let out = tmp.path().join(rel);
        let o = run(&["--db", s(&db), "--session", "1", "--out", s(&out)]);
        assert_eq!(o.status.code(), Some(2), "{rel} must be rejected");
        assert!(String::from_utf8_lossy(&o.stderr).contains("fixtures/private/"));
        assert!(!out.exists(), "{rel}");
    }
}

#[cfg(unix)]
#[test]
fn private_check_uses_the_parent_real_path() {
    let tmp = tempfile::tempdir().unwrap();
    let db = make_db(tmp.path());
    // A link to a real `fixtures/private` directory is accepted...
    let real = tmp.path().join("real/fixtures/private");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, tmp.path().join("link")).unwrap();
    let out = tmp.path().join("link/day.json");
    let o = run(&["--db", s(&db), "--session", "1", "--out", s(&out)]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    // ...but a `fixtures/private` that links elsewhere is not.
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(tmp.path().join("fake/fixtures")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, tmp.path().join("fake/fixtures/private")).unwrap();
    let out = tmp.path().join("fake/fixtures/private/day.json");
    let o = run(&["--db", s(&db), "--session", "1", "--out", s(&out)]);
    assert_eq!(o.status.code(), Some(2));
    assert!(!elsewhere.join("day.json").exists());
}

#[test]
fn raw_export_into_private_writes_pretty_json_with_trailing_newline() {
    let tmp = tempfile::tempdir().unwrap();
    let db = make_db(tmp.path());
    let out = tmp.path().join("fixtures/private/day.json");
    let o = run(&["--db", s(&db), "--session", "1", "--out", s(&out)]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.ends_with("}\n") && text.contains("\n  \"day\": \"2026-03-02\""));
    assert!(text.contains("Secret Client Call"));
}

#[test]
fn anonymise_writes_anywhere_without_the_original_text() {
    let tmp = tempfile::tempdir().unwrap();
    let db = make_db(tmp.path());
    let out = tmp.path().join("days/day.json");
    let args = |seed: &'static str| {
        run(&[
            "--db",
            s(&db),
            "--session",
            "1",
            "--out",
            s(&out),
            "--anonymise",
            "--seed",
            seed,
        ])
    };
    assert!(args("7").status.success());
    let a = std::fs::read_to_string(&out).unwrap();
    assert!(!a.contains("Secret") && a.ends_with('\n'));
    assert!(args("7").status.success());
    assert_eq!(std::fs::read_to_string(&out).unwrap(), a);
    assert!(args("8").status.success());
    assert_ne!(std::fs::read_to_string(&out).unwrap(), a);
}

#[test]
fn seed_requires_anonymise_and_bad_session_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let db = make_db(tmp.path());
    let out = tmp.path().join("fixtures/private/d.json");
    assert!(
        !run(&[
            "--db",
            s(&db),
            "--session",
            "1",
            "--out",
            s(&out),
            "--seed",
            "3"
        ])
        .status
        .success()
    );
    let o = run(&["--db", s(&db), "--session", "9", "--out", s(&out)]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("session 9 not found"));
}
