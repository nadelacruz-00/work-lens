//! The one error every command returns. `message` is fixed copy (mirrored
//! in `src/copy.ts` as `commandErrors`), never a title, URL, token or key.

use serde::Serialize;
use worklens_core::events::EventError;
use worklens_core::llm::error::LlmError;
use worklens_core::pairing::PairingError;
use worklens_core::session::SessionError;
use worklens_core::settings::SettingsError;
use worklens_core::store::StoreError;

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct CommandError {
    pub code: &'static str,
    pub message: String,
}

/// Every code with its fixed copy.
pub const MESSAGES: &[(&str, &str)] = &[
    ("invalid_transition", "That can't be done right now."),
    (
        "degraded",
        "Recording needs the Accessibility and Screen Recording permissions.",
    ),
    ("store", "WorkLens couldn't save that."),
    (
        "disk_full",
        "The disk is full. Free some space to keep recording.",
    ),
    ("pairing", "This browser profile can't be paired."),
    (
        "unsupported_browser",
        "This browser isn't supported yet, so this profile can't be approved.",
    ),
    ("helper", "The browser helper didn't answer. Try again."),
    ("keystore", "The keyring is locked or unavailable."),
    ("platform", "The desktop didn't answer. Try again."),
    ("validation", "Check this value."),
    ("clipboard", "Couldn't copy to the clipboard."),
    ("io", "Couldn't read or write a file."),
    ("internal", "Something went wrong. Try again."),
];

impl CommandError {
    /// An error with `code`'s fixed copy (`internal` copy for an unknown code).
    pub fn new(code: &'static str) -> Self {
        let message = MESSAGES
            .iter()
            .find(|(c, _)| *c == code)
            .or_else(|| MESSAGES.iter().find(|(c, _)| *c == "internal"))
            .map_or("", |(_, m)| m);
        Self {
            code,
            message: message.to_owned(),
        }
    }

    /// A `validation` error with core's inline copy (a fixed string).
    pub fn validation(message: &'static str) -> Self {
        Self {
            code: "validation",
            message: message.to_owned(),
        }
    }

    /// A `validation` error whose inline copy carries a detail the user
    /// typed or caused (a regex compile error), never recorded text.
    pub fn validation_detail(message: String) -> Self {
        Self {
            code: "validation",
            message,
        }
    }
}

fn store_code(e: &StoreError) -> &'static str {
    if e.is_disk_full() {
        "disk_full"
    } else {
        "store"
    }
}

/// The code of a session error (logged instead of its text).
pub fn session_error_code(e: &SessionError) -> &'static str {
    match e {
        SessionError::InvalidTransition { .. } => "invalid_transition",
        SessionError::Store(s)
        | SessionError::Event(EventError::Store(s))
        | SessionError::Pairing(PairingError::Store(s)) => store_code(s),
        SessionError::Event(EventError::Validation(_)) => "validation",
        SessionError::Pairing(PairingError::UnsupportedBrowser) => "unsupported_browser",
        SessionError::Pairing(_) => "pairing",
    }
}

impl From<SessionError> for CommandError {
    fn from(e: SessionError) -> Self {
        match e {
            SessionError::Event(EventError::Validation(m)) => Self::validation(m),
            other => Self::new(session_error_code(&other)),
        }
    }
}

impl From<SettingsError> for CommandError {
    fn from(e: SettingsError) -> Self {
        match e {
            SettingsError::Invalid(m) => Self::validation(m),
            SettingsError::Store(s) => Self::new(store_code(&s)),
        }
    }
}

impl From<StoreError> for CommandError {
    fn from(e: StoreError) -> Self {
        Self::new(store_code(&e))
    }
}

/// The stable code of an LLM error, for `SummaryEvent::error` and logs.
pub fn llm_error_code(e: &LlmError) -> &'static str {
    match e {
        LlmError::Timeout => "timeout",
        LlmError::Server(_) => "server",
        LlmError::RateLimited => "rate_limited",
        LlmError::Unauthorized => "unauthorized",
        LlmError::NoCredits => "no_credits",
        LlmError::ModelUnavailable => "model_unavailable",
        LlmError::BadJson(_) => "bad_json",
        LlmError::Refusal => "refusal",
        LlmError::Empty => "empty",
        LlmError::BadIndices => "bad_indices",
        LlmError::EmptyFrame(_) => "empty_frame",
        LlmError::Rejected(_) => "rejected",
        LlmError::Network(_) => "network",
    }
}
