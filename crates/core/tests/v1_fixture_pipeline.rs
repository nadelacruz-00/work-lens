//! V1 import and anonymiser against a V1-schema database built in a temp dir.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use rusqlite::Connection;
use std::path::Path;
use worklens_core::anonymise::Anonymiser;
use worklens_core::fixtures::{FixtureDay, FixtureEvent, FixtureProject};
use worklens_core::import_v1::{ImportError, read_v1};
use worklens_core::leak::Denylist;

const CANARY: &str = "worklens canary never commit";

/// The V1 `CREATE TABLE` statements, copied from `SessionRepository.cs`.
const V1_SCHEMA: &str = "
CREATE TABLE sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    started_at TEXT NOT NULL,
    ended_at TEXT NULL,
    status TEXT NOT NULL,
    frame_count INTEGER NOT NULL DEFAULT 0,
    skipped_frame_count INTEGER NOT NULL DEFAULT 0,
    paused_seconds REAL NOT NULL DEFAULT 0,
    overview TEXT NULL,
    cost_usd REAL NULL,
    model TEXT NULL,
    summary_error TEXT NULL
);
CREATE TABLE frames (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id INTEGER NOT NULL,
    captured_at TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    file_name TEXT NOT NULL,
    process_name TEXT NOT NULL DEFAULT '',
    window_title TEXT NOT NULL DEFAULT '',
    monitor_device TEXT NOT NULL DEFAULT '',
    width INTEGER NOT NULL DEFAULT 0,
    height INTEGER NOT NULL DEFAULT 0,
    hash INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
);
CREATE TABLE timeline (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id INTEGER NOT NULL,
    started_at TEXT NOT NULL,
    ended_at TEXT NOT NULL,
    title TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT 'Work',
    apps TEXT NOT NULL DEFAULT '',
    details TEXT NOT NULL DEFAULT '',
    confidence REAL NULL,
    FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
);
";

// 2026-03-02T09:00:00.000+01:00 = 08:00:00 UTC.
const T0: i64 = 1_772_438_400_000;

fn v1_db(dir: &Path) -> Connection {
    let conn = Connection::open(dir.join("worklens.db")).unwrap();
    conn.execute_batch(V1_SCHEMA).unwrap();
    conn.execute_batch(&format!(
        "
INSERT INTO sessions (id, started_at, ended_at, status, overview, cost_usd, model) VALUES
 (1, '2026-03-02T09:00:00.000+01:00', '2026-03-02T10:30:00.250+01:00', 'Completed',
    'Mostly {CANARY} and emails', 0.0123, 'gpt-x'),
 (2, '2026-03-02T13:00:00.000+01:00', NULL, 'Running', NULL, NULL, NULL),
 (3, '2026-03-03T09:00:00.000+01:00', '2026-03-03T09:10:00.000+01:00', 'Completed', NULL, NULL, NULL);
INSERT INTO frames (session_id, captured_at, sequence, file_name, process_name, window_title) VALUES
 (1, '2026-03-02T09:00:05.500+01:00', 2, 'b.jpg', 'chrome.exe', 'Board - https://tracker.acme.example/board/42?q=1 - Chrome'),
 (1, '2026-03-02T09:00:00.000+01:00', 1, 'a.jpg', 'Code.exe', 'main.rs - {CANARY}');
INSERT INTO timeline (session_id, started_at, ended_at, title, category, apps, details, confidence) VALUES
 (1, '2026-03-02T09:00:00.000+01:00', '2026-03-02T09:45:00.000+01:00', 'Fix {CANARY} bug', 'Coding',
    'Code.exe|chrome.exe', 'Edited parser' || char(10) || 'Read {CANARY} notes', 0.8),
 (1, '2026-03-02T09:45:00.000+01:00', '2026-03-02T10:30:00.250+01:00', 'Invoice review', 'Billing', '', '', NULL);
"
    ))
    .unwrap();
    conn
}

fn raw_day() -> FixtureDay {
    let tmp = tempfile::tempdir().unwrap();
    let conn = v1_db(tmp.path());
    let mut day = read_v1(&conn, &[1, 2]).unwrap();
    day.projects.push(FixtureProject {
        id: 7,
        name: format!("Project {CANARY}"),
    });
    day.events.push(FixtureEvent {
        source: "browser".into(),
        app_id: Some("firefox".into()),
        title: Some(format!("Page {CANARY}")),
        url: Some(format!(
            "https://{}.example.com/a/b?x=1#f",
            CANARY.replace(' ', "-")
        )),
        profile: Some("Work".into()),
        project_id: Some(7),
        started_at_ms: T0,
        ended_at_ms: Some(T0 + 1000),
        hidden: false,
        hidden_reason: None,
        afk: false,
    });
    day.events.push(FixtureEvent {
        source: "shell".into(),
        app_id: Some("vault".into()),
        title: None,
        url: None,
        profile: None,
        project_id: None,
        started_at_ms: T0 + 1000,
        ended_at_ms: None,
        hidden: true,
        hidden_reason: Some("hidden_app".into()),
        afk: false,
    });
    day.sessions[1].model = Some(format!("{}-llm", CANARY.replace(' ', "-")));
    day.yesterday_ref = Some(format!("Yesterday: {CANARY}!"));
    day
}

#[test]
fn read_v1_maps_every_field_and_timestamp() {
    let tmp = tempfile::tempdir().unwrap();
    let conn = v1_db(tmp.path());
    let day = read_v1(&conn, &[2, 1]).unwrap();

    assert_eq!(day.schema, 1);
    assert_eq!(day.day, "2026-03-02");
    assert_eq!(day.tz_offset_minutes, 60);
    assert_eq!(day.sessions.len(), 2);
    let s1 = &day.sessions[0];
    assert_eq!(s1.id, 1);
    assert_eq!(s1.started_at_ms, T0);
    assert_eq!(s1.ended_at_ms, Some(T0 + 90 * 60_000 + 250));
    assert_eq!(s1.model.as_deref(), Some("gpt-x"));
    assert_eq!(s1.cost_usd, Some(0.0123));
    assert!(s1.overview.as_deref().unwrap().contains(CANARY));
    let s2 = &day.sessions[1];
    assert_eq!(s2.id, 2);
    assert_eq!(s2.started_at_ms, T0 + 4 * 3_600_000);
    assert_eq!(s2.ended_at_ms, None);
    assert_eq!(s2.overview, None);

    // Frames are ordered by sequence.
    assert_eq!(day.frames.len(), 2);
    assert_eq!(day.frames[0].captured_at_ms, T0);
    assert_eq!(day.frames[0].app, "Code.exe");
    assert_eq!(day.frames[1].captured_at_ms, T0 + 5500);
    assert_eq!(day.frames[1].session_id, 1);
    assert!(day.frames[1].window.contains("tracker.acme.example"));

    assert_eq!(day.tasks.len(), 2);
    let t = &day.tasks[0];
    assert_eq!(
        (t.session_id, t.start_ms, t.end_ms),
        (1, T0, T0 + 45 * 60_000)
    );
    assert_eq!(t.title, format!("Fix {CANARY} bug"));
    assert_eq!(t.category, "Coding");
    assert_eq!(t.apps, vec!["Code.exe", "chrome.exe"]);
    assert_eq!(
        t.details,
        vec!["Edited parser".to_string(), format!("Read {CANARY} notes")]
    );
    assert_eq!(t.confidence, Some(0.8));
    assert!(day.tasks[1].apps.is_empty() && day.tasks[1].details.is_empty());
    assert_eq!(day.tasks[1].confidence, None);
    assert!(day.events.is_empty() && day.projects.is_empty() && day.yesterday_ref.is_none());
}

#[test]
fn read_v1_rejects_mixed_days_and_unknown_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let conn = v1_db(tmp.path());
    assert!(matches!(
        read_v1(&conn, &[1, 3]),
        Err(ImportError::MixedDays)
    ));
    assert!(matches!(
        read_v1(&conn, &[99]),
        Err(ImportError::SessionNotFound(99))
    ));
    assert!(matches!(read_v1(&conn, &[]), Err(ImportError::NoSessions)));
}

#[test]
fn anonymised_output_is_stable_per_seed_and_differs_across_seeds() {
    let raw = raw_day();
    let a = serde_json::to_string(&Anonymiser::new(42).day(&raw)).unwrap();
    let b = serde_json::to_string(&Anonymiser::new(42).day(&raw)).unwrap();
    let c = serde_json::to_string(&Anonymiser::new(43).day(&raw)).unwrap();
    assert_eq!(a, b);
    assert_ne!(a, c);
}

#[test]
fn anonymised_output_has_no_denylist_hits() {
    let denylist = Denylist::parse(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/denylist.txt"),
        )
        .unwrap(),
    )
    .unwrap();
    let raw = raw_day();
    let raw_json = serde_json::to_string_pretty(&raw).unwrap();
    assert!(
        !denylist.scan(&raw_json).is_empty(),
        "raw day must trip the guard"
    );
    for seed in [0, 1, 42, u64::MAX] {
        let out = serde_json::to_string_pretty(&Anonymiser::new(seed).day(&raw)).unwrap();
        assert!(denylist.scan(&out).is_empty(), "seed {seed}: {out}");
        assert!(!out.contains("acme"), "seed {seed}");
    }
}

#[test]
fn anonymised_day_preserves_structure_numbers_and_categories() {
    let raw = raw_day();
    let out = Anonymiser::new(5).day(&raw);
    assert_eq!(out.day, raw.day);
    assert_eq!(out.tz_offset_minutes, raw.tz_offset_minutes);
    assert_eq!(out.sessions.len(), raw.sessions.len());
    assert_eq!(out.frames.len(), raw.frames.len());
    assert_eq!(out.tasks.len(), raw.tasks.len());
    for (o, r) in out.tasks.iter().zip(&raw.tasks) {
        assert_eq!((o.start_ms, o.end_ms), (r.start_ms, r.end_ms));
        assert_eq!(o.session_id, r.session_id);
        assert_eq!(o.confidence, r.confidence);
        assert_eq!(o.apps.len(), r.apps.len());
        assert_eq!(o.details.len(), r.details.len());
        assert_eq!(o.title.split(' ').count(), r.title.split(' ').count());
    }
    assert_eq!(out.tasks[0].category, "Coding");
    assert_eq!(out.tasks[1].category, "Other");
    for (o, r) in out.sessions.iter().zip(&raw.sessions) {
        assert_eq!(
            (o.id, o.started_at_ms, o.ended_at_ms),
            (r.id, r.started_at_ms, r.ended_at_ms)
        );
        assert_eq!(o.cost_usd, r.cost_usd);
        assert_eq!(o.model.is_some(), r.model.is_some());
        assert_eq!(o.overview.is_some(), r.overview.is_some());
    }
    // Same input -> same output across sessions, frames and tasks.
    assert_eq!(out.frames[1].app, out.tasks[0].apps[1]);
    assert!(out.tasks[0].apps[0].starts_with("app-"));
    // Events and projects.
    assert_eq!(out.events[1].title, None);
    assert_eq!(out.events[1].url, None);
    assert_eq!(out.events[1].hidden_reason.as_deref(), Some("hidden_app"));
    assert_eq!(out.events[0].started_at_ms, T0);
    assert_eq!(out.events[0].project_id, Some(7));
    assert_eq!(out.projects[0].id, 7);
    assert_ne!(out.projects[0].name, raw.projects[0].name);
}

#[test]
fn model_names_are_kept_only_for_public_providers() {
    let mut raw = raw_day();
    raw.sessions[0].model = Some("google/gemini-2.5-flash".into());
    let out = Anonymiser::new(3).day(&raw);
    assert_eq!(
        out.sessions[0].model.as_deref(),
        Some("google/gemini-2.5-flash")
    );
    let replaced = out.sessions[1].model.as_deref().unwrap();
    assert!(replaced.starts_with("model-"), "{replaced}");
}
