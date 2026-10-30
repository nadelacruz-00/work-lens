//! Timing lines for the three operations whose p99 is tracked (see
//! `docs/perf.md`). One info line per operation: the `span` field names it,
//! `elapsed_ms` is the wall time in milliseconds and `ok` the outcome. Nothing else is logged on
//! the line, so no title, URL or frame content can reach it.

use std::time::Instant;

/// One captured frame: the platform capture plus decode and dHash.
pub const SPAN_CAPTURE: &str = "capture";
/// One pass-1 batch send, retries and backoff included.
pub const SPAN_BATCH_SEND: &str = "batch_send";
/// One pass-2 (end-of-day) run, retries and fallback models included.
pub const SPAN_PASS2: &str = "pass2";

/// Writes the timing line for `span`, started at `started`, for an operation
/// that succeeded.
pub fn log_elapsed(span: &'static str, started: Instant) {
    log_elapsed_ok(span, started, true);
}

/// Writes the timing line for `span` with its outcome: `ok` is false for an
/// operation that failed, so failures show in the stats too.
pub fn log_elapsed_ok(span: &'static str, started: Instant, ok: bool) {
    let elapsed_ms = (started.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
    tracing::info!(target: "worklens::perf", span, elapsed_ms, ok, "timed");
}
