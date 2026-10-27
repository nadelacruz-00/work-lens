//! Test support: records the audit lines a test's thread writes.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};

/// One audit line: its kind and the other fields as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLine {
    pub kind: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<AuditLine>>>);

struct Collect(BTreeMap<String, String>);

impl Visit for Collect {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.insert(field.name().to_owned(), format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_owned(), value.to_owned());
    }
}

impl<S: Subscriber> Layer<S> for Sink {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        if event.metadata().target() != "worklens::audit" {
            return;
        }
        let mut fields = Collect(BTreeMap::new());
        event.record(&mut fields);
        let kind = fields.0.remove("audit").unwrap_or_default();
        fields.0.remove("message");
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(AuditLine {
                kind,
                fields: fields.0,
            });
    }
}

/// Records the audit lines written on this thread while it is alive (like
/// the crate's log capture, it keeps a second dispatcher alive so a
/// callsite first hit on another thread still reaches it).
pub struct AuditCapture {
    sink: Sink,
    _guard: tracing::subscriber::DefaultGuard,
    _keep: tracing::Dispatch,
}

impl AuditCapture {
    pub fn start() -> Self {
        let sink = Sink::default();
        let guard =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(sink.clone()));
        let keep = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        tracing::callsite::rebuild_interest_cache();
        Self {
            sink,
            _guard: guard,
            _keep: keep,
        }
    }

    /// Every audit line so far, oldest first.
    pub fn lines(&self) -> Vec<AuditLine> {
        self.sink
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The kinds written so far.
    pub fn kinds(&self) -> Vec<String> {
        self.lines().into_iter().map(|l| l.kind).collect()
    }
}
