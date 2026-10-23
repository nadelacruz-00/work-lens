//! `worklens eod`: recorded renders equal the Task 14 goldens; `--live` guards.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run(args: &[&str], key: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_worklens"));
    cmd.arg("eod")
        .args(args)
        .env_remove("WORKLENS_OPENROUTER_KEY");
    if let Some(k) = key {
        cmd.env("WORKLENS_OPENROUTER_KEY", k);
    }
    cmd.output().unwrap()
}

fn days(name: &str) -> String {
    root()
        .join("fixtures/days")
        .join(name)
        .to_str()
        .unwrap()
        .to_string()
}

/// Rendered body of an insta snapshot (text after the `---` header).
fn golden(name: &str) -> String {
    let path = root().join(format!(
        "crates/core/tests/snapshots/render_goldens__{name}.snap"
    ));
    // A CRLF checkout (Windows `core.autocrlf=true`) must compare equal.
    let text = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    let body = text.splitn(3, "---\n").nth(2).unwrap();
    body.trim_end().to_string()
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone())
        .unwrap()
        .trim_end()
        .to_string()
}

fn recorded(day: &str, extra: &[&str]) -> Output {
    let fixture = days(&format!("{day}.json"));
    let rec = days(&format!("{day}.pass2.json"));
    let mut args = vec!["--fixture", &fixture, "--recorded", &rec];
    args.extend_from_slice(extra);
    run(&args, None)
}

#[test]
fn client_by_status_md_matches_golden() {
    let o = recorded(
        "day-a",
        &["--client", "--group", "status", "--format", "md"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), golden("client_day-a_by_status_md"));
}

#[test]
fn defaults_are_client_status_md() {
    let o = recorded("day-b", &[]);
    assert_eq!(stdout(&o), golden("client_day-b_by_status_md"));
}

#[test]
fn client_by_project_html_matches_golden() {
    let o = recorded("day-c", &["--group", "project", "--format", "html"]);
    assert_eq!(stdout(&o), golden("client_day-c_by_project_html"));
}

#[test]
fn client_text_matches_golden() {
    let o = recorded("day-a", &["--format", "text"]);
    assert_eq!(stdout(&o), golden("client_day-a_by_status_txt"));
}

#[test]
fn personal_matches_golden() {
    let o = recorded("day-a", &["--personal"]);
    assert_eq!(stdout(&o), golden("personal_day-a_md"));
}

#[test]
fn empty_day_prints_nothing_recorded() {
    let fixture = days("empty-day.json");
    let o = run(&["--fixture", &fixture, "--live", "--model", "m"], None);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), "Nothing recorded for 2026-10-22.");
}

#[test]
fn live_without_key_exits_2() {
    let fixture = days("day-a.json");
    let o = run(&["--fixture", &fixture, "--live", "--model", "m"], None);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("WORKLENS_OPENROUTER_KEY"));
}

#[test]
fn argument_conflicts_are_rejected() {
    let fixture = days("day-a.json");
    let rec = days("day-a.pass2.json");
    // neither source
    assert_eq!(run(&["--fixture", &fixture], None).status.code(), Some(2));
    // both sources
    let both = [
        "--fixture",
        &fixture,
        "--recorded",
        &rec,
        "--live",
        "--model",
        "m",
    ];
    assert_eq!(run(&both, None).status.code(), Some(2));
    // live without model
    assert_eq!(
        run(&["--fixture", &fixture, "--live"], None).status.code(),
        Some(2)
    );
    // personal with client
    let pc = [
        "--fixture",
        &fixture,
        "--recorded",
        &rec,
        "--personal",
        "--client",
    ];
    assert_eq!(run(&pc, None).status.code(), Some(2));
}

#[test]
fn bad_recorded_content_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.json");
    std::fs::write(&bad, "not json").unwrap();
    let fixture = days("day-a.json");
    let o = run(
        &["--fixture", &fixture, "--recorded", bad.to_str().unwrap()],
        None,
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(!o.stderr.is_empty());
}
