//! Observability: structured logs, counters, the last-errors ring and audit lines.
//!
//! * [`init_logging`] installs a `tracing` JSON subscriber writing
//!   `worklens-YYYY-MM-DD.json` (one file per local day) in a log directory
//!   and keeps the newest 7 files. Every line passes a redactor first, so a
//!   token-like value, a secret field or a URL query string never reaches
//!   the file.
//! * [`Counters`] (atomics) count what the capture and gate paths decide;
//!   [`counters`] is the process-wide set and [`Counters::snapshot`] its
//!   serialisable view.
//! * [`LastErrors`] keeps the newest 20 warn/error events (`ts`, `code`,
//!   `message`); [`last_errors`] is the process-wide ring, fed by the
//!   subscriber installed by [`init_logging`].
//! * [`audit`] writes one structured info line per [`AuditEvent`].

mod audit;
mod counters;
mod logging;
mod perf;
mod redact;
mod ring;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

pub use audit::{AuditEvent, audit};
pub use counters::{Counter, Counters, CountersSnapshot, counters};
pub use logging::{
    KEEP_DAYS, LogGuard, default_log_dir, default_log_dir_from, flush_logs, init_default_logging,
    init_logging, is_log_name, open_logs, prune_logs,
};
pub use perf::{SPAN_BATCH_SEND, SPAN_CAPTURE, SPAN_PASS2, log_elapsed, log_elapsed_ok};
pub use ring::{ErrorRecord, LastErrors, last_errors};

#[cfg(test)]
mod tests;
