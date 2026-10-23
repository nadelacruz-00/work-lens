//! `worklens day` prints a day's timeline from a database built through `EventLog`.

use std::process::{Command, Output};
use std::sync::Arc;
use worklens_core::events::{EventLog, SessionSignal, ShellFocus};
use worklens_core::store::Store;
use worklens_core::time::FakeClock;

const DAY: i64 = 1_792_627_200_000; // 2026-10-22T00:00:00Z
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

fn focus(class: &str, title: &str, id: u64, ts: i64, hidden: bool) -> ShellFocus {
    ShellFocus {
        wm_class: Some(class.into()),
        title: Some(title.into()),
        window_id: Some(id),
        hidden,
        hidden_reason: None,
        ts_ms: ts,
    }
}

fn build(path: &std::path::Path) {
    let store = Store::open(path).unwrap();
    let mut log = EventLog::new(Arc::new(FakeClock::new(DAY)));
    log.on_shell_focus(&store, &focus("code", "main.rs", 1, DAY + 9 * HOUR, false))
        .unwrap();
    log.on_shell_focus(
        &store,
        &focus("bank", "Account 42", 2, DAY + 10 * HOUR, true),
    )
    .unwrap();
    log.on_shell_focus(
        &store,
        &focus("firefox", "Docs", 3, DAY + 10 * HOUR + 30 * MIN, false),
    )
    .unwrap();
    log.on_session(&store, SessionSignal::Locked, DAY + 12 * HOUR)
        .unwrap();
    log.on_session(&store, SessionSignal::Unlocked, DAY + 13 * HOUR)
        .unwrap();
    log.on_shell_focus(&store, &focus("code", "lib.rs", 1, DAY + 13 * HOUR, false))
        .unwrap();
    log.close_open(&store, DAY + 14 * HOUR).unwrap();
}

fn day(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_worklens"))
        .arg("day")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn prints_work_hidden_and_away_rows_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("w.db");
    build(&db);
    let out = day(&["--db", db.to_str().unwrap(), "--date", "2026-10-22"]);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        text,
        "09:00–10:00  code  main.rs\n\
         10:00–10:30  Hidden  \n\
         10:30–12:00  firefox  Docs\n\
         12:00–13:00  Away  \n\
         13:00–14:00  code  lib.rs\n"
    );
    assert!(!text.contains("bank") && !text.contains("Account"));
}

#[test]
fn tz_offset_shifts_the_day_and_the_times() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("w.db");
    build(&db);
    let out = day(&[
        "--db",
        db.to_str().unwrap(),
        "--date",
        "2026-10-22",
        "--tz-offset-minutes",
        "-60",
    ]);
    let text = String::from_utf8(out.stdout).unwrap();
    // Local day is 01:00Z .. 01:00Z next day; 09:00Z shows as 08:00.
    assert!(text.starts_with("08:00–09:00  code  main.rs\n"), "{text}");
}

#[test]
fn bad_date_exits_2_and_missing_db_exits_1() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("w.db");
    build(&db);
    let out = day(&["--db", db.to_str().unwrap(), "--date", "nope"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("worklens: "));
    let out = day(&["--db", "/nonexistent-dir/x.db", "--date", "2026-10-22"]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn an_empty_day_prints_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("w.db");
    build(&db);
    let out = day(&["--db", db.to_str().unwrap(), "--date", "2026-10-23"]);
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
}
