//! `worklens logs stats`: p50/p95/p99 of the timing lines per span name.

use crate::import_v1::Failure;
use chrono::NaiveDate;
use clap::{Args, Subcommand};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Args)]
pub struct Logs {
    #[command(subcommand)]
    command: LogsCommand,
}

#[derive(Debug, Subcommand)]
enum LogsCommand {
    /// p50/p95/p99 per span name (capture, batch_send, pass2) over the last N days.
    Stats(StatsArgs),
}

#[derive(Debug, Args)]
struct StatsArgs {
    /// Days to include, today counted (the app keeps 7).
    #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u32).range(1..=3650))]
    days: u32,
    /// Log directory (default: the app's log directory).
    #[arg(long)]
    dir: Option<PathBuf>,
}

/// Percentiles of one span name, in milliseconds, over all samples (failed
/// ones included).
#[derive(Debug, Clone, PartialEq)]
pub struct SpanStats {
    pub count: usize,
    pub ok: usize,
    pub failed: usize,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
}

/// The result of reading the window: stats per span plus the log files that
/// could not be read at all.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub spans: BTreeMap<String, SpanStats>,
    pub unreadable: Vec<String>,
}

pub fn run(args: Logs) -> Result<(), Failure> {
    let LogsCommand::Stats(args) = args.command;
    let dir = args
        .dir
        .or_else(worklens_core::telemetry::default_log_dir)
        .ok_or_else(|| Failure {
            code: 1,
            message: "no log directory (no home directory)".to_owned(),
        })?;
    let today = chrono::Local::now().date_naive();
    let stats = stats(&dir, args.days, today).map_err(|e| Failure {
        code: 1,
        message: format!("{}: {e}", dir.display()),
    })?;
    print!("{}", render(&stats));
    Ok(())
}

/// Reads the log files of the last `days` days up to `today` in `dir` and
/// computes the percentiles per span name. Files outside the window and
/// lines that are not timing lines are skipped; a line that is not valid
/// UTF-8 is decoded lossily (it just fails to parse), and a file that cannot
/// be read at all is listed in `unreadable`.
pub fn stats(dir: &Path, days: u32, today: NaiveDate) -> std::io::Result<Report> {
    let first = today
        .checked_sub_days(chrono::Days::new(u64::from(days.saturating_sub(1))))
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "--days is out of range")
        })?;
    let mut samples: BTreeMap<String, Vec<(f64, bool)>> = BTreeMap::new();
    let mut unreadable = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        let Some(day) = log_day(&name) else { continue };
        if day < first || day > today {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            unreadable.push(name);
            continue;
        };
        for raw in bytes.split(|&b| b == b'\n') {
            if let Some((span, ms, ok)) = timing(&String::from_utf8_lossy(raw)) {
                samples.entry(span).or_default().push((ms, ok));
            }
        }
    }
    unreadable.sort();
    let spans = samples
        .into_iter()
        .map(|(span, v)| {
            let ok = v.iter().filter(|(_, ok)| *ok).count();
            let mut ms: Vec<f64> = v.iter().map(|(ms, _)| *ms).collect();
            ms.sort_by(f64::total_cmp);
            let stats = SpanStats {
                count: ms.len(),
                ok,
                failed: ms.len() - ok,
                p50: percentile(&ms, 50),
                p95: percentile(&ms, 95),
                p99: percentile(&ms, 99),
            };
            (span, stats)
        })
        .collect();
    Ok(Report { spans, unreadable })
}

fn log_day(name: &str) -> Option<NaiveDate> {
    if !worklens_core::telemetry::is_log_name(name) {
        return None;
    }
    NaiveDate::parse_from_str(
        name.strip_prefix("worklens-")?.strip_suffix(".json")?,
        "%Y-%m-%d",
    )
    .ok()
}

/// `(span, elapsed_ms, ok)` of a timing line; `None` for anything else. A
/// line without an `ok` field (older logs) counts as ok.
fn timing(line: &str) -> Option<(String, f64, bool)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if value.get("target")?.as_str()? != "worklens::perf" {
        return None;
    }
    let fields = value.get("fields")?;
    let span = fields.get("span")?.as_str()?;
    let ms = fields.get("elapsed_ms")?.as_f64()?;
    let ok = fields.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
    (ms.is_finite() && ms >= 0.0).then(|| (span.to_owned(), ms, ok))
}

/// Nearest-rank percentile of a sorted, non-empty slice.
fn percentile(sorted: &[f64], p: usize) -> f64 {
    let rank = (p * sorted.len()).div_ceil(100).max(1);
    sorted[rank - 1]
}

pub fn render(report: &Report) -> String {
    let mut out = String::new();
    if report.spans.is_empty() {
        out.push_str("no timing lines in the window\n");
    } else {
        out.push_str(&format!(
            "{:<12} {:>6} {:>6} {:>6} {:>10} {:>10} {:>10}\n",
            "span", "count", "ok", "failed", "p50 ms", "p95 ms", "p99 ms"
        ));
        for (span, s) in &report.spans {
            out.push_str(&format!(
                "{span:<12} {:>6} {:>6} {:>6} {:>10.1} {:>10.1} {:>10.1}\n",
                s.count, s.ok, s.failed, s.p50, s.p95, s.p99
            ));
        }
    }
    if !report.unreadable.is_empty() {
        out.push_str(&format!(
            "{} unreadable file(s): {}\n",
            report.unreadable.len(),
            report.unreadable.join(", ")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(span: &str, ms: f64) -> String {
        format!(
            r#"{{"timestamp":"2026-10-27T10:00:00Z","level":"INFO","fields":{{"message":"timed","span":"{span}","elapsed_ms":{ms}}},"target":"worklens::perf"}}"#
        )
    }

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn percentiles_per_span_over_the_day_window() {
        let dir = tempfile::tempdir().unwrap();
        let today = day("2026-10-27");
        // 1..=100 ms of capture spread over two in-window files.
        let (a, b): (Vec<_>, Vec<_>) = (1..=100).partition(|n| n % 2 == 0);
        let write = |name: &str, lines: Vec<String>| {
            std::fs::write(dir.path().join(name), lines.join("\n")).unwrap();
        };
        let mut first: Vec<String> = a.iter().map(|&n| line("capture", f64::from(n))).collect();
        first.push("not json at all".to_owned());
        first.push(r#"{"fields":{"message":"audit","audit":"hide_app"}}"#.to_owned());
        first.push(line("pass2", 4000.0));
        write("worklens-2026-10-27.json", first);
        let mut second: Vec<String> = b.iter().map(|&n| line("capture", f64::from(n))).collect();
        second.push(line("batch_send", 1500.5));
        write("worklens-2026-10-21.json", second);
        // Outside the 7-day window (first day is 2026-10-21): ignored.
        write("worklens-2026-10-20.json", vec![line("capture", 99999.0)]);
        // Not a log name: ignored.
        write("notes.json", vec![line("capture", 99999.0)]);

        let got = stats(dir.path(), 7, today).unwrap().spans;
        let capture = &got["capture"];
        assert_eq!(capture.count, 100);
        assert_eq!((capture.p50, capture.p95, capture.p99), (50.0, 95.0, 99.0));
        assert_eq!(got["pass2"].p99, 4000.0);
        assert_eq!(got["batch_send"].count, 1);
        assert_eq!(got.len(), 3);

        // A one-day window sees only today's file.
        let today_only = stats(dir.path(), 1, today).unwrap().spans;
        assert_eq!(today_only["capture"].count, 50);
        assert!(!today_only.contains_key("batch_send"));
    }

    #[test]
    fn render_lists_spans_and_handles_an_empty_window() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("worklens-2026-10-27.json"),
            line("pass2", 12.34),
        )
        .unwrap();
        let text = render(&stats(dir.path(), 7, day("2026-10-27")).unwrap());
        assert!(text.contains("pass2") && text.contains("12.3"), "{text}");
        assert_eq!(
            render(&Report::default()),
            "no timing lines in the window\n"
        );
    }

    #[test]
    fn a_missing_directory_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(stats(&dir.path().join("nope"), 7, day("2026-10-27")).is_err());
    }

    fn failed_line(span: &str, ms: f64) -> String {
        line(span, ms).replace(r#""elapsed_ms""#, r#""ok":false,"elapsed_ms""#)
    }

    #[test]
    fn failed_samples_count_in_the_percentiles_and_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let lines = [
            line("capture", 10.0),
            line("capture", 20.0),
            failed_line("capture", 900.0),
        ];
        std::fs::write(
            dir.path().join("worklens-2026-10-27.json"),
            lines.join("\n"),
        )
        .unwrap();
        let report = stats(dir.path(), 7, day("2026-10-27")).unwrap();
        let c = &report.spans["capture"];
        assert_eq!((c.count, c.ok, c.failed), (3, 2, 1));
        assert_eq!(c.p99, 900.0);
        let text = render(&report);
        assert!(text.contains("failed") && text.contains("900.0"), "{text}");
    }

    #[test]
    fn a_non_perf_event_with_span_fields_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let other = line("capture", 5.0).replace("worklens::perf", "worklens::other");
        let no_target = r#"{"fields":{"span":"capture","elapsed_ms":7.0}}"#.to_owned();
        std::fs::write(
            dir.path().join("worklens-2026-10-27.json"),
            [other, no_target, line("pass2", 1.0)].join("\n"),
        )
        .unwrap();
        let report = stats(dir.path(), 7, day("2026-10-27")).unwrap();
        assert_eq!(report.spans.keys().collect::<Vec<_>>(), ["pass2"]);
    }

    #[test]
    fn huge_day_counts_are_rejected_not_a_panic() {
        use clap::Parser;
        #[derive(Parser)]
        struct W {
            #[command(subcommand)]
            c: LogsCommand,
        }
        assert!(W::try_parse_from(["w", "stats", "--days", "200000000"]).is_err());
        assert!(W::try_parse_from(["w", "stats", "--days", "0"]).is_err());
        assert!(W::try_parse_from(["w", "stats", "--days", "3650"]).is_ok());
        // The library function itself returns an error instead of panicking.
        let dir = tempfile::tempdir().unwrap();
        assert!(stats(dir.path(), u32::MAX, day("2026-10-27")).is_err());
    }

    #[test]
    fn invalid_utf8_loses_only_its_line_and_unreadable_files_are_named() {
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = line("capture", 10.0).into_bytes();
        bytes.extend_from_slice(b"\n\xff\xfe broken line\n");
        bytes.extend_from_slice(line("capture", 30.0).as_bytes());
        std::fs::write(dir.path().join("worklens-2026-10-27.json"), bytes).unwrap();
        // A directory with a log name cannot be read as a file.
        std::fs::create_dir(dir.path().join("worklens-2026-10-26.json")).unwrap();
        let report = stats(dir.path(), 7, day("2026-10-27")).unwrap();
        assert_eq!(report.spans["capture"].count, 2);
        assert_eq!(report.unreadable, ["worklens-2026-10-26.json"]);
        assert!(render(&report).contains("1 unreadable file(s): worklens-2026-10-26.json"));
    }
}
