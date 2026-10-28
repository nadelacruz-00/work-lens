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
        "helper_connects",
        "extension_relinks",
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
            fallback_models: vec!["a/b".into()],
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

// XDG/HOME semantics only; the Windows/macOS data dir is a recorded carry-forward.
#[cfg(unix)]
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

#[test]
fn flush_drains_the_writer_while_the_guard_is_still_alive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut guard = open_logs(dir.path(), 7).expect("open");
    tracing::dispatcher::with_default(guard.dispatch(), || {
        tracing::error!(code = "last_words", "final line before exit");
    });
    guard.flush();
    // The guard is not dropped: the line must already be on disk.
    let lines = read_lines(dir.path());
    assert!(
        lines
            .iter()
            .any(|l| l["fields"]["message"] == "final line before exit"),
        "{lines:?}"
    );
    drop(guard);
}

#[test]
fn flush_logs_without_an_installed_guard_is_harmless() {
    flush_logs();
    flush_logs();
}

#[test]
fn redaction_covers_titles_fragments_nested_urls_and_plain_strings() {
    let (_dir, lines, raw) = logs(|| {
        let title = String::from("Quarterly payroll - Confidential");
        tracing::info!(title = %title, window_title = "Secret plans", "focus");
        // A plain String named like a secret: only the redactor can stop it.
        let api_key = String::from("plain-string-key-12345");
        tracing::info!(api_key = %api_key, "a plain string key");
        tracing::info!(
            url = "https://example.com/page#access_token=frag999",
            "fragment only"
        );
        tracing::info!(
            payload = r#"{"link":"https://example.com/x?sig=nested777"}"#,
            "nested"
        );
        tracing::info!(jpeg = 1234, bytes = 99, "sizes");
    });
    for needle in [
        "Quarterly payroll",
        "Secret plans",
        "plain-string-key-12345",
        "frag999",
        "nested777",
    ] {
        assert!(!raw.contains(needle), "{needle} leaked: {raw}");
    }
    assert!(raw.contains("https://example.com/page"));
    assert!(raw.contains("https://example.com/x"));
    // Still one JSON object per line.
    assert!(lines.len() >= 5);
    let key_line = lines
        .iter()
        .find(|l| l["fields"]["message"] == "a plain string key")
        .expect("line");
    assert_eq!(key_line["fields"]["api_key"], "[redacted]");
}

#[test]
fn the_ring_keeps_the_error_cause_redacted() {
    let (_dir, _l, _r) = logs(|| {
        tracing::warn!(
            code = "cause_probe",
            error = "failed at https://h.example/p?token=zz11",
            "step failed"
        );
    });
    let rec = last_errors()
        .snapshot()
        .into_iter()
        .find(|e| e.code == "cause_probe")
        .expect("record");
    assert_eq!(rec.message, "step failed");
    let cause = rec.error.expect("cause");
    assert!(cause.contains("https://h.example/p"));
    assert!(!cause.contains("zz11"));
}

#[test]
fn without_a_log_file_the_ring_and_a_stderr_fallback_still_work() {
    #[derive(Clone, Default)]
    struct Buf(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("lock").extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let buf = Buf::default();
    let dispatch = logging::fallback_dispatch(buf.clone());
    tracing::dispatcher::with_default(&dispatch, || {
        tracing::error!(code = "fallback_probe", "no file but still counted");
        tracing::info!(code = "fallback_info", "info is dropped by the fallback");
    });
    assert!(
        last_errors()
            .snapshot()
            .iter()
            .any(|e| e.code == "fallback_probe")
    );
    let text = String::from_utf8(buf.0.lock().expect("lock").clone()).expect("utf8");
    assert!(text.contains("no file but still counted"), "{text}");
    assert!(!text.contains("fallback_info"));
}

#[test]
fn an_unopenable_log_dir_is_an_error_not_a_panic() {
    let file = tempfile::NamedTempFile::new().expect("file");
    // A path below a regular file cannot be created.
    assert!(open_logs(&file.path().join("logs"), 7).is_err());
}

#[test]
fn a_timing_line_carries_only_the_span_elapsed_ms_and_ok() {
    let (_dir, lines, _) = logs(|| {
        log_elapsed(SPAN_PASS2, std::time::Instant::now());
    });
    let line = lines
        .iter()
        .find(|l| l["fields"]["span"] == "pass2")
        .expect("the timing line");
    assert_eq!(line["level"], "INFO");
    assert!(
        line["fields"]["elapsed_ms"]
            .as_f64()
            .is_some_and(|ms| ms >= 0.0)
    );
    let keys: Vec<_> = line["fields"].as_object().expect("fields").keys().collect();
    assert_eq!(line["fields"]["ok"], true);
    assert_eq!(keys.len(), 4, "{keys:?}");
}

#[test]
fn a_failed_timing_line_says_ok_false() {
    let (_dir, lines, _) = logs(|| {
        log_elapsed_ok(SPAN_CAPTURE, std::time::Instant::now(), false);
    });
    let line = lines
        .iter()
        .find(|l| l["fields"]["span"] == "capture")
        .expect("the timing line");
    assert_eq!(line["fields"]["ok"], false);
    let mut keys: Vec<_> = line["fields"]
        .as_object()
        .expect("fields")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    assert_eq!(keys, ["elapsed_ms", "message", "ok", "span"]);
}
