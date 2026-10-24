//! Frame capture helpers shared by the platform crates, and the capture
//! policy (behind the `tokio` feature) that decides when to capture.

pub mod dhash;
pub mod envelope;
#[cfg(feature = "tokio")]
pub mod frames;
#[cfg(feature = "tokio")]
pub mod policy;

/// Which capture cap was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapScope {
    /// Frames kept for one event.
    Event,
    /// Frames kept for the whole session.
    Session,
}

impl CapScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Event => "event",
            Self::Session => "session",
        }
    }
}

/// Errors raised while capturing or processing frames.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CaptureError {
    /// The bytes were empty or not a decodable image.
    #[error("image decode failed: {0}")]
    Decode(String),
    /// A capture cap was reached; capture stops for that event or session.
    #[error("capture cap reached for this {}", scope.as_str())]
    CapReached { scope: CapScope },
    /// The caller-supplied capturer failed (platform error, no window, ...).
    #[error("capture failed: {0}")]
    Capture(String),
    /// The target window no longer had the focus, so the platform captured
    /// nothing (a focus change raced the capture). Not a failure: the tick
    /// is skipped without a notice and the next focus decides again.
    #[error("the target window no longer has the focus")]
    NotFocused,
}
