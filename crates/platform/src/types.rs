//! Shared platform types.

use std::pin::Pin;

/// A boxed, sendable stream.
pub type BoxStream<'a, T> = Pin<Box<dyn futures_core::Stream<Item = T> + Send + 'a>>;

/// The focused window changed. When `hidden`, the identifying fields are `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusEvent {
    pub wm_class: Option<String>,
    pub title: Option<String>,
    pub pid: Option<u32>,
    pub window_id: Option<u64>,
    pub hidden: bool,
    /// Why the window is hidden; `None` when not hidden, or hidden for a
    /// reason this build does not know. Names no window.
    pub hidden_reason: Option<HiddenReason>,
    /// Milliseconds since the Unix epoch.
    pub ts_ms: i64,
}

/// Why a focused window is hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiddenReason {
    /// WorkLens's own window.
    OwnApp,
    /// An app the user chose to hide.
    HiddenApp,
    /// A window without an app class (hidden to fail closed).
    NoClass,
}

/// Session state changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionSignal {
    Locked,
    Unlocked,
    Idle,
    Active,
    /// The machine is about to sleep (logind `PrepareForSleep(true)`).
    Sleep,
    /// The machine woke (logind `PrepareForSleep(false)`).
    Wake,
}

/// The settled link to a present backend helper (the GNOME Shell extension).
/// Its absence is reported by [`PlatformEvent::ExtensionGone`] instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkStatus {
    /// Capture, picker and signals work.
    Paired,
    /// Present, but pairing was refused or failed; capture is unavailable.
    NotPaired,
    /// Present with an interface older than the client needs.
    TooOld { need: u32, found: u32 },
}

/// Events a platform backend emits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformEvent {
    Focus(FocusEvent),
    Session(SessionSignal),
    /// The helper left the bus (or is no longer trusted).
    ExtensionGone,
    /// The helper is back; sent once its link has settled, so capabilities
    /// read on receipt are current. A [`PlatformEvent::Link`] follows.
    ExtensionBack,
    /// The settled link changed: on connect, after the helper comes back,
    /// and whenever a relink or re-pair ends in a different state. It comes
    /// before the state the helper re-announces on that pairing (session,
    /// focus), so a consumer may reset its view of that state on receipt.
    Link(LinkStatus),
}

/// Capture failures.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CaptureError {
    #[error("no focused window")]
    NoFocus,
    #[error("focused window is hidden")]
    Hidden,
    #[error("access denied")]
    AccessDenied,
    #[error("not paired with the extension")]
    NotPaired,
    #[error("extension gone")]
    ExtensionGone,
    #[error("extension too old: need interface {need}, found {found}")]
    ExtensionTooOld { need: u32, found: u32 },
    #[error("bad arguments: {0}")]
    BadArgs(String),
    #[error("timed out")]
    Timeout,
    #[error("backend error: {0}")]
    Backend(String),
}

/// Parameters for capturing the focused window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureRequest {
    pub include_cursor: bool,
    pub scale_percent: u32,
    pub jpeg_quality: u32,
    /// The window the caller expects to be focused (the one its gate
    /// approved, from [`FocusEvent::window_id`]). When set, a backend that
    /// knows window ids captures nothing unless that window has the focus
    /// ([`CaptureError::NoFocus`]). `None` captures whatever is focused.
    pub window_id: Option<u64>,
}

impl CaptureRequest {
    pub const SCALE_RANGE: std::ops::RangeInclusive<u32> = 10..=100;
    pub const QUALITY_RANGE: std::ops::RangeInclusive<u32> = 30..=95;

    /// Validates `scale_percent` (10..=100) and `jpeg_quality` (30..=95).
    pub fn new(
        include_cursor: bool,
        scale_percent: u32,
        jpeg_quality: u32,
    ) -> Result<Self, CaptureError> {
        if !Self::SCALE_RANGE.contains(&scale_percent) {
            return Err(CaptureError::BadArgs(format!(
                "scale_percent {scale_percent} outside 10..=100"
            )));
        }
        if !Self::QUALITY_RANGE.contains(&jpeg_quality) {
            return Err(CaptureError::BadArgs(format!(
                "jpeg_quality {jpeg_quality} outside 30..=95"
            )));
        }
        Ok(Self {
            include_cursor,
            scale_percent,
            jpeg_quality,
            window_id: None,
        })
    }

    /// The same request, bound to `window_id` (see [`Self::window_id`]).
    pub fn for_window(self, window_id: Option<u64>) -> Self {
        Self { window_id, ..self }
    }
}

impl Default for CaptureRequest {
    fn default() -> Self {
        Self {
            include_cursor: false,
            scale_percent: 60,
            jpeg_quality: 70,
            window_id: None,
        }
    }
}

/// One captured JPEG frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedFrame {
    pub jpeg: Vec<u8>,
    /// Milliseconds since the Unix epoch at which the capture was requested
    /// (just before the call to the backend), not when the reply arrived.
    pub captured_at_ms: i64,
    /// The window actually captured, when the backend reports it (`None`
    /// otherwise). A caller that asked for a window drops a frame whose id
    /// is not that window.
    pub window_id: Option<u64>,
}

/// The extension's own settings (its GSettings), the single source of truth
/// for hidden apps and the idle threshold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionSettings {
    /// `wm_class` values that are never captured. The own app is always
    /// hidden and never listed.
    pub hidden_apps: Vec<String>,
    /// Minutes without input before the session counts as idle (1..=30).
    pub idle_threshold_minutes: u32,
}

/// A partial update of [`ExtensionSettings`]; `None` leaves a field as it is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtensionSettingsPatch {
    pub hidden_apps: Option<Vec<String>>,
    pub idle_threshold_minutes: Option<u32>,
}

/// What the tray should show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayState {
    Idle,
    Recording { label: String },
    Paused { label: String },
    Degraded,
}

/// User actions from the tray menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    PauseResume,
    StopSummarize,
    Open,
    Quit,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(scale: u32, quality: u32) -> Result<CaptureRequest, CaptureError> {
        CaptureRequest::new(false, scale, quality)
    }

    #[test]
    fn scale_bounds() {
        assert!(matches!(req(9, 70), Err(CaptureError::BadArgs(_))));
        assert!(req(10, 70).is_ok());
        assert!(req(100, 70).is_ok());
        assert!(matches!(req(101, 70), Err(CaptureError::BadArgs(_))));
    }

    #[test]
    fn quality_bounds() {
        assert!(matches!(req(60, 29), Err(CaptureError::BadArgs(_))));
        assert!(req(60, 30).is_ok());
        assert!(req(60, 95).is_ok());
        assert!(matches!(req(60, 96), Err(CaptureError::BadArgs(_))));
    }

    #[test]
    fn default_request() {
        let d = CaptureRequest::default();
        assert_eq!(
            (
                d.include_cursor,
                d.scale_percent,
                d.jpeg_quality,
                d.window_id
            ),
            (false, 60, 70, None)
        );
    }

    #[test]
    fn a_request_can_be_bound_to_a_window() {
        let r = req(50, 80).unwrap();
        assert_eq!(r.window_id, None);
        let bound = r.for_window(Some(42));
        assert_eq!(bound.window_id, Some(42));
        assert_eq!(
            (
                bound.include_cursor,
                bound.scale_percent,
                bound.jpeg_quality
            ),
            (false, 50, 80)
        );
        assert_eq!(bound.for_window(None), r);
    }
}
