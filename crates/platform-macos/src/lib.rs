//! The macOS platform backend.
//!
//! WorkLens runs focus tracking, capture, session signals and the Keychain
//! in-process: macOS gives these to any app that holds the Accessibility and
//! Screen Recording permissions, so no helper process and no pairing exist.
//! See `docs/plans/macos-port.md` (waves M2 to M4).
//!
//! Only the `connect` entry point exists so far. It returns the null
//! platform (Degraded) until the native parts land.

use std::sync::Arc;

use worklens_platform::Platform;

/// The platform backend for this process.
pub async fn connect() -> Arc<dyn Platform> {
    Arc::new(worklens_platform::null::NullPlatform)
}

/// Whether the keystore can be used, without reading a secret. `Err` is a
/// message for people.
pub async fn keystore_status() -> Result<(), String> {
    Err("no keystore backend in this build yet".to_owned())
}
