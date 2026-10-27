use super::*;
use crate::secret::Secret;
use std::path::Path;

fn read_lines(dir: &Path) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).expect("log dir") {
        let path = entry.expect("entry").path();
        let text = std::fs::read_to_string(&path).expect("log file");
        for line in text.lines() {
            out.push(serde_json::from_str(line).unwrap_or_else(|e| panic!("{line}: {e}")));
        }
    }
    out
}

fn logs(f: impl FnOnce()) -> (tempfile::TempDir, Vec<serde_json::Value>, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let guard = open_logs(dir.path(), 7).expect("open logs");
    tracing::dispatcher::with_default(guard.dispatch(), f);
    drop(guard);
    let lines = read_lines(dir.path());
    let raw: String = std::fs::read_dir(dir.path())
        .expect("dir")
        .map(|e| std::fs::read_to_string(e.expect("e").path()).expect("read"))
        .collect();
    (dir, lines, raw)
}

#[test]
fn a_log_line_is_one_json_object_in_a_dated_file() {
    let (dir, lines, _) = logs(|| {
        tracing::warn!(
            session_id = 3,
            event_id = 9,
            batch_id = 4,
            app_id = "firefox",
            code = "spill_failed",
            "batch spilled"
        );
    });
    let line = lines
        .iter()
        .find(|l| l["fields"]["message"] == "batch spilled")
        .expect("the line");
    assert_eq!(line["level"], "WARN");
    assert!(line["timestamp"].is_string());
    assert_eq!(line["fields"]["session_id"], 3);
    assert_eq!(line["fields"]["event_id"], 9);
    assert_eq!(line["fields"]["batch_id"], 4);
    assert_eq!(line["fields"]["app_id"], "firefox");
    assert_eq!(line["fields"]["code"], "spill_failed");
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .expect("dir")
        .map(|e| e.expect("e").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    let re = regex::Regex::new(r"^worklens-\d{4}-\d{2}-\d{2}\.json$").expect("re");
    assert!(re.is_match(&names[0]), "{names:?}");
}

#[test]
fn secrets_tokens_and_url_queries_never_reach_the_file() {
    let token = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    let (_dir, _lines, raw) = logs(|| {
        let key = Secret::new("sk-or-v1-supersecret".to_string());
        tracing::info!(api_key = ?key, "key shown as secret");
        tracing::info!(token = token, "pair token");
        tracing::info!(note = format!("raw {token} inline"), "hex in text");
        tracing::info!(
            url = "https://example.com/doc?token=abc123&q=private",
            "visited"
        );
        tracing::warn!("fetch https://example.com/a/b?session=zzz9 failed");
    });
    for needle in ["sk-or-v1-supersecret", token, "abc123", "q=private", "zzz9"] {
        assert!(!raw.contains(needle), "{needle} leaked: {raw}");
    }
    assert!(raw.contains("[redacted]"));
    assert!(raw.contains("https://example.com/doc"));
}

#[test]
fn prune_keeps_the_newest_seven_log_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    for day in 1..=10 {
        std::fs::write(
            dir.path().join(format!("worklens-2026-01-{day:02}.json")),
            "{}\n",
        )
        .expect("w");
    }
    std::fs::write(dir.path().join("notes.txt"), "keep").expect("w");
    let removed = prune_logs(dir.path(), 7).expect("prune");
    assert_eq!(removed, 3);
    let mut left: Vec<String> = std::fs::read_dir(dir.path())
        .expect("dir")
        .map(|e| e.expect("e").file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left.len(), 8);
    assert_eq!(left[0], "notes.txt");
    assert_eq!(left[1], "worklens-2026-01-04.json");
    assert_eq!(left[7], "worklens-2026-01-10.json");
}

#[test]
fn init_prunes_old_files_and_keeps_seven_with_today() {
    let dir = tempfile::tempdir().expect("tempdir");
    for day in 1..=10 {
        std::fs::write(
            dir.path().join(format!("worklens-2020-01-{day:02}.json")),
            "{}\n",
        )
        .expect("w");
    }
    let guard = open_logs(dir.path(), 7).expect("open");
    drop(guard);
    let n = std::fs::read_dir(dir.path()).expect("dir").count();
    assert_eq!(n, 7);
}

#[test]
fn the_error_ring_keeps_the_newest_twenty() {
    let ring = LastErrors::new();
    for i in 0..25 {
        ring.push(&format!("code_{i}"), &format!("message {i}"));
    }
    let all = ring.snapshot();
    assert_eq!(all.len(), 20);
    assert_eq!(all[0].code, "code_5");
    assert_eq!(all[19].code, "code_24");
    assert_eq!(all[19].message, "message 24");
    assert!(!all[0].ts.is_empty());
}

#[test]
fn warnings_and_errors_reach_the_ring_but_info_does_not() {
    let (_dir, _l, _r) = logs(|| {
        tracing::info!(code = "ring_info_probe", "info is not an error");
        tracing::error!(code = "ring_probe", "something broke");
    });
    let ring = last_errors().snapshot();
    assert!(
        ring.iter()
            .any(|e| e.code == "ring_probe" && e.message == "something broke")
    );
    assert!(!ring.iter().any(|e| e.code == "ring_info_probe"));
}

#[test]
fn counters_snapshot_serialises_every_counter() {
    let c = Counters::new();
    c.frames_captured.inc();
    c.frames_captured.inc();
    c.gate_timeout.inc();
    c.batches_ok.add(3);
    let s = c.snapshot();
    assert_eq!(s.frames_captured, 2);
    assert_eq!(s.gate_timeout, 1);
    assert_eq!(s.batches_ok, 3);
    let v = serde_json::to_value(s).expect("json");
    for key in [
        "frames_captured",
        "frames_skipped",
        "frames_deduped",
        "frames_spilled",
        "frames_purged",
        "batches_ok",
        "batches_failed",
        "batches_permanent",
        "gate_allowed",
        "gate_denied",
        "gate_timeout",
        "reconnects",
        "keystore_pauses",
    ] {
        assert!(v.get(key).is_some(), "{key}");
    }
}

#[test]
fn each_audit_kind_writes_one_line_without_secret_values() {
    let events = [
        AuditEvent::ApproveProfile { profile_id: 5 },
        AuditEvent::RevokeProfile { profile_id: 5 },
        AuditEvent::HideApp {
            app_id: "slack".into(),
        },
        AuditEvent::UnhideApp {
            app_id: "slack".into(),
        },
        AuditEvent::DiscardFrames {
            batch_id: Some(4),
            count: 12,
        },
        AuditEvent::ChangeApiKey,
        AuditEvent::ChangeModel {
            model: "openai/gpt-4o".into(),
        },
    ];
    let kinds = [
        "approve_profile",
        "revoke_profile",
        "hide_app",
        "unhide_app",
        "discard_frames",
        "change_api_key",
        "change_model",
    ];
    let (_dir, lines, _) = logs(|| {
        for e in &events {
            audit(e);
        }
    });
    let audit_lines: Vec<_> = lines
        .iter()
        .filter(|l| l["target"] == "worklens::audit")
        .collect();
    assert_eq!(audit_lines.len(), kinds.len());
    for kind in kinds {
        let n = audit_lines
            .iter()
            .filter(|l| l["fields"]["audit"] == kind)
            .count();
        assert_eq!(n, 1, "{kind}");
    }
    let key_line = audit_lines
        .iter()
        .find(|l| l["fields"]["audit"] == "change_api_key")
        .expect("line");
    assert_eq!(key_line["level"], "INFO");
}

#[test]
fn the_default_log_dir_is_under_the_data_dir() {
    use std::ffi::OsStr;
    let home = Some(OsStr::new("/home/u"));
    let dir = default_log_dir_from(None, home).expect("dir");
    assert_eq!(dir, Path::new("/home/u/.local/share/worklens/logs"));
    let xdg = default_log_dir_from(Some(OsStr::new("/data")), home).expect("dir");
    assert_eq!(xdg, Path::new("/data/worklens/logs"));
    let relative = default_log_dir_from(Some(OsStr::new("data")), home).expect("dir");
    assert_eq!(relative, Path::new("/home/u/.local/share/worklens/logs"));
    assert_eq!(default_log_dir_from(None, None), None);
}
