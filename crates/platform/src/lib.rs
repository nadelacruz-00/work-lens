//! Platform abstraction for WorkLens.
//!
//! Every OS backend reports what it can do through [`Capabilities`]. The desktop
//! app shows "Degraded" and disables capture when a capability is missing,
//! instead of failing silently.

pub mod keystore;
pub mod null;

pub use keystore::{Keystore, KeystoreError, SecretItem, ensure_frame_key};
#[cfg(any(test, feature = "test-util"))]
pub use keystore::{MemoryKeystore, UnavailableKeystore};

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
