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
    #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u32).range(1..))]
    days: u32,
    /// Log directory (default: the app's log directory).
    #[arg(long)]
    dir: Option<PathBuf>,
}

/// Percentiles of one span name, in milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub struct SpanStats {
    pub count: usize,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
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
/// lines that are not timing lines are skipped.
pub fn stats(
    dir: &Path,
    days: u32,
    today: NaiveDate,
) -> std::io::Result<BTreeMap<String, SpanStats>> {
    let first = today - chrono::Days::new(u64::from(days.saturating_sub(1)));
    let mut samples: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        let Some(day) = log_day(&name) else { continue };
        if day < first || day > today {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        for line in text.lines() {
            if let Some((span, ms)) = timing(line) {
                samples.entry(span).or_default().push(ms);
            }
        }
    }
    Ok(samples
        .into_iter()
        .map(|(span, mut v)| {
            v.sort_by(f64::total_cmp);
            let stats = SpanStats {
                count: v.len(),
                p50: percentile(&v, 50),
                p95: percentile(&v, 95),
                p99: percentile(&v, 99),
            };
            (span, stats)
        })
        .collect())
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

/// `(span, elapsed_ms)` of a timing line; `None` for anything else.
fn timing(line: &str) -> Option<(String, f64)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let fields = value.get("fields")?;
    let span = fields.get("span")?.as_str()?;
    let ms = fields.get("elapsed_ms")?.as_f64()?;
    (ms.is_finite() && ms >= 0.0).then(|| (span.to_owned(), ms))
}

/// Nearest-rank percentile of a sorted, non-empty slice.
fn percentile(sorted: &[f64], p: usize) -> f64 {
    let rank = (p * sorted.len()).div_ceil(100).max(1);
    sorted[rank - 1]
}

pub fn render(stats: &BTreeMap<String, SpanStats>) -> String {
    if stats.is_empty() {
        return "no timing lines in the window\n".to_owned();
    }
    let mut out = format!(
        "{:<12} {:>6} {:>10} {:>10} {:>10}\n",
        "span", "count", "p50 ms", "p95 ms", "p99 ms"
    );
    for (span, s) in stats {
        out.push_str(&format!(
            "{span:<12} {:>6} {:>10.1} {:>10.1} {:>10.1}\n",
            s.count, s.p50, s.p95, s.p99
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

        let got = stats(dir.path(), 7, today).unwrap();
        let capture = &got["capture"];
        assert_eq!(capture.count, 100);
        assert_eq!((capture.p50, capture.p95, capture.p99), (50.0, 95.0, 99.0));
        assert_eq!(got["pass2"].p99, 4000.0);
        assert_eq!(got["batch_send"].count, 1);
        assert_eq!(got.len(), 3);

        // A one-day window sees only today's file.
        let today_only = stats(dir.path(), 1, today).unwrap();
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
        assert_eq!(render(&BTreeMap::new()), "no timing lines in the window\n");
    }

    #[test]
    fn a_missing_directory_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(stats(&dir.path().join("nope"), 7, day("2026-10-27")).is_err());
    }
}
