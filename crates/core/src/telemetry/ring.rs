//! The last 20 warn/error events, for the Diagnostics panel.

use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

use super::redact::redact;

const CAPACITY: usize = 20;

/// One remembered error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErrorRecord {
    /// RFC 3339 UTC time.
    pub ts: String,
    pub code: String,
    pub message: String,
    /// The `error` field (the cause) when the event had one, redacted.
    pub error: Option<String>,
}

/// A ring of the newest [`CAPACITY`] errors.
#[derive(Debug, Default)]
pub struct LastErrors(Mutex<VecDeque<ErrorRecord>>);

impl LastErrors {
    pub const fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    /// Records an error; both strings pass the redactor.
    pub fn push(&self, code: &str, message: &str) {
        self.push_with(code, message, None);
    }

    /// [`Self::push`] with the error cause.
    pub fn push_with(&self, code: &str, message: &str, error: Option<&str>) {
        let record = ErrorRecord {
            ts: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            code: redact(code),
            message: redact(message),
            error: error.map(redact),
        };
        let mut ring = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if ring.len() == CAPACITY {
            ring.pop_front();
        }
        ring.push_back(record);
    }

    /// Oldest first.
    pub fn snapshot(&self) -> Vec<ErrorRecord> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }
}

static LAST_ERRORS: LastErrors = LastErrors::new();

/// The process-wide ring.
pub fn last_errors() -> &'static LastErrors {
    &LAST_ERRORS
}

/// Feeds warn/error events (their `message` and `code` fields only) to the
/// process-wide ring.
pub(crate) struct RingLayer;

#[derive(Default)]
struct Fields {
    message: String,
    code: Option<String>,
    error: Option<String>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message = value.to_owned(),
            "code" => self.code = Some(value.to_owned()),
            "error" => self.error = Some(value.to_owned()),
            _ => {}
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "message" => self.message = format!("{value:?}"),
            "code" => self.code = Some(format!("{value:?}")),
            "error" => self.error = Some(format!("{value:?}")),
            _ => {}
        }
    }
}

impl<S: Subscriber> Layer<S> for RingLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        if *event.metadata().level() > Level::WARN {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        let code = fields
            .code
            .unwrap_or_else(|| event.metadata().target().to_owned());
        last_errors().push_with(&code, &fields.message, fields.error.as_deref());
    }
}
