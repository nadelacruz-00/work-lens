//! Platform abstraction for WorkLens.
//!
//! Every OS backend reports what it can do through [`Capabilities`]. The desktop
//! app shows "Degraded" and disables capture when a capability is missing,
//! instead of failing silently.

#[cfg(unix)]
pub mod ipc;
pub mod keystore;
pub mod null;
pub mod types;

#[cfg(any(test, feature = "test-util"))]
pub use keystore::MemoryKeystore;
pub use keystore::{Keystore, KeystoreError, SecretItem, UnavailableKeystore, ensure_frame_key};
pub use types::{
    BoxStream, CaptureError, CaptureRequest, CapturedFrame, ExtensionSettings,
    ExtensionSettingsPatch, FocusEvent, HiddenReason, LinkStatus, PlatformEvent, SessionSignal,
    TrayAction, TrayState,
};
use worklens_core::BoxFuture;

/// What the current platform backend can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    /// Focus-change events for the active window.
    pub focus: bool,
    /// Capturing the focused window only.
    pub capture: bool,
    /// Interactive "choose a window to hide" picker.
    pub picker: bool,
}

/// An OS backend: events, capture, keystore, tray.
pub trait Platform: Send + Sync {
    /// Focus and session events, plus helper liveness and link status
    /// (`ExtensionGone`, `ExtensionBack`, `Link`). A backend without a
    /// helper never sends the last three.
    ///
    /// Single consumer: the first call returns the stream; every later call
    /// returns a stream that ends immediately.
    fn events(&self) -> BoxStream<'static, PlatformEvent>;
    /// Captures the focused window. With [`CaptureRequest::window_id`] set,
    /// only that window: a backend that knows window ids answers
    /// [`CaptureError::NoFocus`] when another window has the focus, and
    /// reports the window it captured in [`CapturedFrame::window_id`].
    fn capture_focused<'a>(
        &'a self,
        req: CaptureRequest,
    ) -> BoxFuture<'a, Result<CapturedFrame, CaptureError>>;
    /// Lets the user pick a window; returns its `wm_class`.
    fn pick_window<'a>(&'a self) -> BoxFuture<'a, Result<String, CaptureError>>;
    /// The OS keystore.
    fn keystore(&self) -> &dyn Keystore;
    /// What this backend can do.
    fn capabilities(&self) -> Capabilities;
    /// Updates the tray; whether the tray host took the state. `false` (no
    /// tray, the extension gone, unpaired or failing) means the tray still
    /// shows something else, so the caller pushes it again later.
    fn set_tray<'a>(&'a self, state: &'a TrayState) -> BoxFuture<'a, bool>;
    /// Actions the user picked from the tray.
    ///
    /// Single consumer: the first call returns the stream; every later call
    /// returns a stream that ends immediately.
    fn tray_actions(&self) -> BoxStream<'static, TrayAction>;
    /// Runs the helper pairing sequence now, bypassing any on-demand rate
    /// limit; the link it settles on arrives as [`PlatformEvent::Link`]. A
    /// backend without a helper does nothing.
    fn relink(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    /// The extension's settings (hidden apps, idle threshold). A backend
    /// without an extension answers `Backend("unsupported")`.
    fn extension_settings(&self) -> BoxFuture<'_, Result<ExtensionSettings, CaptureError>> {
        Box::pin(async { Err(CaptureError::Backend("unsupported".into())) })
    }
    /// Applies a partial update to the extension's settings; it takes effect
    /// at once, with no restart.
    fn set_extension_settings<'a>(
        &'a self,
        _patch: &'a ExtensionSettingsPatch,
    ) -> BoxFuture<'a, Result<(), CaptureError>> {
        Box::pin(async { Err(CaptureError::Backend("unsupported".into())) })
    }
}
