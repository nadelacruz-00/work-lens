//! The macOS platform backend.
//!
//! WorkLens runs focus tracking, capture, session signals and the Keychain
//! in-process: macOS gives these to any app that holds the Accessibility and
//! Screen Recording permissions, so no helper process and no pairing exist.
//! The `Link` event reports the Accessibility permission until M4 replaces
//! link states with permission states (`docs/plans/macos-port.md`).
//!
//! The pure parts (`tracker`, `jpeg`, `settings_file`) build and test on
//! any OS. On other targets `connect` returns the null platform.

pub mod jpeg;
#[cfg(target_os = "macos")]
mod macos;
pub mod settings_file;
pub mod tracker;

use std::sync::Arc;

use worklens_platform::Platform;

/// The platform backend for this process. Call it once: it starts the
/// focus and power threads.
pub async fn connect() -> Arc<dyn Platform> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(macos::MacPlatform::start())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(worklens_platform::null::NullPlatform)
    }
}

/// The macOS privacy permissions of this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    pub accessibility: bool,
    pub screen_recording: bool,
}

/// This process's permissions; `None` on other OSes. Never prompts.
pub fn permissions() -> Option<Permissions> {
    #[cfg(target_os = "macos")]
    {
        Some(macos::permissions())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Whether the keystore answers, without reading a secret. `Err` is a
/// message for people.
pub async fn keystore_status() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(macos::keychain_status)
            .await
            .map_err(|_| "keychain check failed".to_owned())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("no keystore backend on this OS".to_owned())
    }
}
