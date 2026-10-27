//! Every message Rust pushes to the webview, and the DTOs they carry.
//!
//! Privacy: no DTO carries a hidden row's title, an event URL, a pairing
//! token or its hash, or the API key (`dto_json_never_carries_tokens_or_urls`).

use serde::Serialize;

use crate::notices::NoticeChange;

/// A Rust → webview message; [`TauriSink`] emits [`UiEvent::name`] with the
/// payload, tests record them with `testing::RecordingSink`.
#[derive(Debug, Clone, PartialEq)]
pub enum UiEvent {
    Session(SessionView),
    Notice(NoticeChange),
    Pairing(PairingState),
    Summary(SummaryEvent),
    Toast(String),
    /// The no-tray modal; the phase of the session the close found.
    CloseRequested(&'static str),
    WindowHidden(bool),
}

impl UiEvent {
    /// The webview event name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Session(_) => "session",
            Self::Notice(_) => "notice",
            Self::Pairing(_) => "pairing",
            Self::Summary(_) => "summary",
            Self::Toast(_) => "toast",
            Self::CloseRequested(_) => "close-requested",
            Self::WindowHidden(_) => "window-hidden",
        }
    }
}

/// Where [`UiEvent`]s go. Never blocks.
pub trait UiSink: Send + Sync {
    fn emit(&self, event: UiEvent);
}

/// The session as the webview sees it. `rev` grows with every change, so a
/// snapshot and an event can be ordered (the higher `rev` wins).
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub rev: u64,
    pub phase: &'static str,
    pub session_id: Option<i64>,
    pub started_at_ms: Option<i64>,
    pub paused_until_ms: Option<i64>,
    pub away: Option<&'static str>,
    pub capture_paused: Vec<&'static str>,
    pub degraded: bool,
    pub linking: bool,
}

/// One browser-extension profile for the Privacy view.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileView {
    pub id: i64,
    pub browser: String,
    pub name: String,
    pub first_seen_ms: i64,
    /// The approved profile approving this one would replace
    /// (`pairing::superseded_by`).
    pub supersedes: Option<i64>,
    /// Whether its browser is one WorkLens supports (`browser_family`).
    pub supported: bool,
}

/// The pairing lists and helper state. `version` grows with every emit.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PairingState {
    pub version: u64,
    pub pending: Vec<ProfileView>,
    pub approved: Vec<ProfileView>,
    pub ignored: Vec<ProfileView>,
    /// Browsers with a live native-host connection.
    pub connected_browsers: Vec<String>,
    /// Profiles that reported from another browser than they paired from.
    pub wrong_browser: Vec<String>,
}

/// How a Stop & Summarize (or a regenerate) ended.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SummaryEvent {
    /// "stop" | "regenerate"
    pub source: &'static str,
    /// "drafted" | "nothing" | "failed" | "cancelled"
    pub outcome: &'static str,
    pub draft_id: Option<i64>,
    /// The `LlmError` code when failed, e.g. "unauthorized".
    pub error: Option<&'static str>,
}

/// The header's cost pill and date.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HeaderInfo {
    pub cost_today_usd: f64,
    pub tokens_today: i64,
    pub unknown_cost_calls: usize,
    /// YYYY-MM-DD, local.
    pub today: String,
}

/// One activity-feed row. `app` is the display label; hidden and away rows
/// carry neither an app nor a title, and no row carries an event URL.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FeedRowView {
    /// "captured" | "visible" | "hidden" | "away" | "manual"
    pub kind: &'static str,
    pub event_id: i64,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub app: Option<String>,
    pub title: Option<String>,
    /// The hidden reason id of a hidden row.
    pub reason: Option<&'static str>,
    /// Hidden rows folded into this one (1 when none).
    pub count: u32,
}

/// Where the next older page starts: pass both back to `get_feed`.
#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FeedCursor {
    pub before_ms: i64,
    pub before_id: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FeedPageView {
    pub rows: Vec<FeedRowView>,
    pub has_earlier: bool,
    /// Set when `has_earlier`.
    pub cursor: Option<FeedCursor>,
}

/// The header's evidence line.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum EvidenceView {
    Nothing,
    Waiting,
    Captured {
        at_ms: i64,
        app: Option<String>,
        profile: Option<String>,
    },
    Hidden {
        reason: &'static str,
    },
    Away {
        since_ms: i64,
    },
    /// Capture is paused; the first reason.
    Paused {
        reason: &'static str,
    },
}

/// A batch that failed for good and still holds frames.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FailedBatchView {
    pub batch_id: i64,
    pub ordinal: u32,
    pub frames: usize,
}

/// Emits to every webview of the app.
pub struct TauriSink(pub tauri::AppHandle);

impl UiSink for TauriSink {
    fn emit(&self, event: UiEvent) {
        use tauri::Emitter;
        let name = event.name();
        let sent = match event {
            UiEvent::Session(v) => self.0.emit(name, v),
            UiEvent::Notice(v) => self.0.emit(name, v),
            UiEvent::Pairing(v) => self.0.emit(name, v),
            UiEvent::Summary(v) => self.0.emit(name, v),
            UiEvent::Toast(v) => self.0.emit(name, v),
            UiEvent::CloseRequested(v) => self.0.emit(name, v),
            UiEvent::WindowHidden(v) => self.0.emit(name, v),
        };
        if let Err(e) = sent {
            tracing::warn!(event = name, error = %e, code = "webview_emit_failed", "webview event not emitted");
        }
    }
}

#[cfg(test)]
mod tests {
    use worklens_core::events::browser::BrowserKind;
    use worklens_core::pairing::{ExtensionMessage, PairingToken};

    use super::*;
    use crate::commands::session;
    use crate::testing::{T0, TestCore};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// Every object key in `v`, recursively.
    fn keys(v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, v) in m {
                    out.push(k.clone());
                    keys(v, out);
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| keys(v, out)),
            _ => {}
        }
    }

    fn assert_clean(json: serde_json::Value) {
        let mut all = Vec::new();
        keys(&json, &mut all);
        for k in &all {
            let k = k.to_ascii_lowercase();
            assert!(
                !k.contains("token") && !k.contains("url") && !k.contains("sha"),
                "key {k:?} in {json}"
            );
        }
        let text = json.to_string();
        assert!(!text.contains(TOKEN), "{text}");
        assert!(!text.contains("https://"), "{text}");
    }

    #[tokio::test]
    async fn dto_json_never_carries_tokens_or_urls() {
        let t = TestCore::build();
        let view = session::start_session(&t.core).await.expect("start");
        let token = PairingToken::parse(TOKEN).expect("token");
        let outcome = t
            .core
            .session
            .on_extension(ExtensionMessage {
                browser: Some("firefox".into()),
                profile: "Work".into(),
                token,
                kind: BrowserKind::Focus,
                url: Some("https://example.com/private?q=1".into()),
                title: Some("Docs".into()),
                ts_ms: T0,
            })
            .await
            .expect("admitted");
        assert!(outcome.is_some(), "asks to pair");
        let pairing = session::get_pairing_state(&t.core).await.expect("pairing");
        assert_eq!(pairing.pending.len(), 1);
        let summary = SummaryEvent {
            source: "stop",
            outcome: "failed",
            draft_id: None,
            error: Some("unauthorized"),
        };
        for json in [
            serde_json::to_value(&pairing),
            serde_json::to_value(&view),
            serde_json::to_value(&summary),
        ] {
            assert_clean(json.expect("serialises"));
        }
        // And what the webview receives for them.
        for e in t.sink.events() {
            let json = match e {
                UiEvent::Session(v) => serde_json::to_value(v),
                UiEvent::Pairing(v) => serde_json::to_value(v),
                UiEvent::Summary(v) => serde_json::to_value(v),
                _ => continue,
            };
            assert_clean(json.expect("serialises"));
        }
    }

    #[test]
    fn event_names() {
        assert_eq!(UiEvent::CloseRequested("paused").name(), "close-requested");
        assert_eq!(UiEvent::WindowHidden(true).name(), "window-hidden");
        assert_eq!(UiEvent::Toast(String::new()).name(), "toast");
    }
}
