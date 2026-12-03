//! The native macOS backend. Two threads feed one event channel: the
//! sampler (focus, lock and idle, every 250 ms) and the power thread
//! (sleep and wake from IOKit).
//!
//! The only module with `unsafe` code in the workspace: every block
//! carries a `SAFETY` comment.

#![allow(unsafe_code)]

mod capture;
mod ffi;
mod focus;
mod keychain;
mod power;

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll as TaskPoll};
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use worklens_core::BoxFuture;
use worklens_platform::{
    BoxStream, Capabilities, CaptureError, CaptureRequest, CapturedFrame, ExtensionSettings,
    ExtensionSettingsPatch, Keystore, LinkStatus, Platform, PlatformEvent, TrayAction, TrayState,
};

use crate::settings_file;
use crate::tracker::{Focus, Poll, Tracker};

pub use keychain::status as keychain_status;

pub fn permissions() -> crate::Permissions {
    crate::Permissions {
        accessibility: focus::trusted(),
        screen_recording: focus::can_record(),
    }
}

const SAMPLE_EVERY: Duration = Duration::from_millis(250);
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
/// The picker gives up (a cancel) after this long.
const PICK_TIMEOUT: Duration = Duration::from_secs(20);
const PICK_EVERY: Duration = Duration::from_millis(200);

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// A receiver as a stream; a closed one ends at once.
struct RxStream<T>(UnboundedReceiver<T>);

impl<T> futures_core::Stream for RxStream<T> {
    type Item = T;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> TaskPoll<Option<T>> {
        self.0.poll_recv(cx)
    }
}

fn ended<T: Send + 'static>() -> BoxStream<'static, T> {
    let (_, rx) = unbounded_channel();
    Box::pin(RxStream(rx))
}

pub struct MacPlatform {
    events: Mutex<Option<UnboundedReceiver<PlatformEvent>>>,
    settings: Arc<RwLock<ExtensionSettings>>,
    settings_path: Option<PathBuf>,
    keystore: keychain::KeychainKeystore,
}

impl MacPlatform {
    pub fn start() -> Self {
        let settings_path =
            worklens_core::paths::data_dir().map(|d| d.join("platform-settings.json"));
        let loaded = match settings_path.as_deref().map(settings_file::load) {
            Some(Ok(s)) => s,
            Some(Err((s, why))) => {
                tracing::warn!(code = "platform_settings_unreadable", error = %why, "using the default platform settings");
                s
            }
            None => settings_file::defaults(),
        };
        let settings = Arc::new(RwLock::new(loaded));
        let (tx, rx) = unbounded_channel();
        let woke = Arc::new(AtomicBool::new(false));
        power::spawn(tx.clone(), woke.clone());
        spawn_sampler(tx, settings.clone(), woke);
        Self {
            events: Mutex::new(Some(rx)),
            settings,
            settings_path,
            keystore: keychain::KeychainKeystore,
        }
    }

    fn hidden_apps(&self) -> Vec<String> {
        self.settings
            .read()
            .map(|s| s.hidden_apps.clone())
            .unwrap_or_default()
    }

    async fn capture(&self, req: CaptureRequest) -> Result<CapturedFrame, CaptureError> {
        if !focus::can_record() {
            return Err(CaptureError::AccessDenied);
        }
        let before = sample(self.hidden_apps()).await?;
        let (id, title) = match &before {
            Focus::Visible {
                window_id: Some(id),
                title,
                ..
            } => (*id, title.clone()),
            Focus::Hidden(_) => return Err(CaptureError::Hidden),
            _ => return Err(CaptureError::NoFocus),
        };
        if req.window_id.is_some_and(|want| want != id) {
            return Err(CaptureError::NoFocus);
        }
        let window = u32::try_from(id).map_err(|_| CaptureError::NoFocus)?;
        let captured_at_ms = now_ms();
        let px = tokio::time::timeout(
            CAPTURE_TIMEOUT,
            capture::window(window, req.scale_percent, req.include_cursor),
        )
        .await
        .map_err(|_| CaptureError::Timeout)??;
        // The window can change between the check and the pixels (a browser
        // tab switch keeps the window id). Same window and same title, or
        // the frame is dropped.
        match sample(self.hidden_apps()).await? {
            Focus::Visible {
                window_id: Some(now),
                title: t,
                ..
            } if now == id && t == title => {}
            Focus::Hidden(_) => return Err(CaptureError::Hidden),
            _ => return Err(CaptureError::NoFocus),
        }
        let quality = u8::try_from(req.jpeg_quality).unwrap_or(70);
        let jpeg = tokio::task::spawn_blocking(move || {
            crate::jpeg::encode_bgra(px.width, px.height, px.stride, &px.bytes, quality)
        })
        .await
        .map_err(|_| CaptureError::Backend("encoder task failed".into()))?
        .ok_or_else(|| CaptureError::Backend("jpeg encoding failed".into()))?;
        Ok(CapturedFrame {
            jpeg,
            captured_at_ms,
            window_id: Some(id),
        })
    }
}

/// The current focus on a blocking thread. Without the Accessibility
/// permission: `AccessDenied`.
async fn sample(hidden_apps: Vec<String>) -> Result<Focus, CaptureError> {
    tokio::task::spawn_blocking(move || {
        focus::Sampler::new()
            .and_then(|s| s.focus(&hidden_apps))
            .ok_or(CaptureError::AccessDenied)
    })
    .await
    .map_err(|_| CaptureError::Backend("focus task failed".into()))?
}

fn spawn_sampler(
    tx: UnboundedSender<PlatformEvent>,
    settings: Arc<RwLock<ExtensionSettings>>,
    woke: Arc<AtomicBool>,
) {
    let spawned = std::thread::Builder::new()
        .name("worklens-focus".into())
        .spawn(move || {
            let Some(sampler) = focus::Sampler::new() else {
                tracing::error!(code = "ax_unavailable", "no focus events");
                return;
            };
            let mut tracker = Tracker::new();
            // A change of either permission re-sends the link, so the app
            // reads `capabilities()` again (Screen Recording can be removed
            // while WorkLens runs).
            let mut perms: Option<(bool, bool)> = None;
            loop {
                let now_trusted = focus::trusted();
                let now = (now_trusted, focus::can_record());
                if perms != Some(now) {
                    perms = Some(now);
                    tracker.forget_focus();
                    let link = if now_trusted {
                        LinkStatus::Paired
                    } else {
                        LinkStatus::NotPaired
                    };
                    if tx.send(PlatformEvent::Link(link)).is_err() {
                        return;
                    }
                }
                if woke.swap(false, Ordering::SeqCst) {
                    tracker.forget_focus();
                }
                let (hidden, minutes) = settings
                    .read()
                    .map(|s| (s.hidden_apps.clone(), s.idle_threshold_minutes))
                    .unwrap_or_else(|_| (Vec::new(), crate::tracker::IDLE_MINUTES_DEFAULT));
                let poll = Poll {
                    focus: sampler.focus(&hidden),
                    locked: focus::locked(),
                    idle_secs: focus::idle_secs(),
                    idle_minutes: minutes,
                    wall_ms: now_ms(),
                };
                for event in tracker.poll(&poll) {
                    if tx.send(event).is_err() {
                        return;
                    }
                }
                std::thread::sleep(SAMPLE_EVERY);
            }
        });
    if let Err(e) = spawned {
        tracing::error!(code = "focus_thread_failed", error = %e, "no focus events");
    }
}

impl Platform for MacPlatform {
    fn events(&self) -> BoxStream<'static, PlatformEvent> {
        match self.events.lock().ok().and_then(|mut g| g.take()) {
            Some(rx) => Box::pin(RxStream(rx)),
            None => ended(),
        }
    }

    fn capture_focused<'a>(
        &'a self,
        req: CaptureRequest,
    ) -> BoxFuture<'a, Result<CapturedFrame, CaptureError>> {
        Box::pin(self.capture(req))
    }

    /// The picker: the next app the user brings to the front, other than
    /// WorkLens. macOS has no "click a window" picker for other apps, so
    /// bringing an app to the front is the pick. The hidden list is not
    /// applied, so an app that is hidden already can be picked again.
    fn pick_window<'a>(&'a self) -> BoxFuture<'a, Result<String, CaptureError>> {
        Box::pin(async {
            if !focus::trusted() {
                return Err(CaptureError::AccessDenied);
            }
            let deadline = tokio::time::Instant::now() + PICK_TIMEOUT;
            loop {
                if let Focus::Visible { app, .. } = sample(Vec::new()).await? {
                    return Ok(app);
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(CaptureError::Timeout);
                }
                tokio::time::sleep(PICK_EVERY).await;
            }
        })
    }

    fn keystore(&self) -> &dyn Keystore {
        &self.keystore
    }

    fn capabilities(&self) -> Capabilities {
        let focus = focus::trusted();
        Capabilities {
            focus,
            capture: focus && focus::can_record(),
            picker: focus,
        }
    }

    fn set_tray<'a>(&'a self, _state: &'a TrayState) -> BoxFuture<'a, bool> {
        // M4: a Tauri menu-bar item.
        Box::pin(async { false })
    }

    fn tray_actions(&self) -> BoxStream<'static, TrayAction> {
        ended()
    }

    fn extension_settings(&self) -> BoxFuture<'_, Result<ExtensionSettings, CaptureError>> {
        Box::pin(async {
            self.settings
                .read()
                .map(|s| s.clone())
                .map_err(|_| CaptureError::Backend("settings lock poisoned".into()))
        })
    }

    fn set_extension_settings<'a>(
        &'a self,
        patch: &'a ExtensionSettingsPatch,
    ) -> BoxFuture<'a, Result<(), CaptureError>> {
        Box::pin(async move {
            let current = self
                .settings
                .read()
                .map(|s| s.clone())
                .map_err(|_| CaptureError::Backend("settings lock poisoned".into()))?;
            let next = settings_file::apply(&current, patch).map_err(CaptureError::BadArgs)?;
            let path = self
                .settings_path
                .clone()
                .ok_or_else(|| CaptureError::Backend("no data directory".into()))?;
            let to_save = next.clone();
            tokio::task::spawn_blocking(move || settings_file::save(&path, &to_save))
                .await
                .map_err(|_| CaptureError::Backend("settings task failed".into()))?
                .map_err(|e| CaptureError::Backend(format!("cannot save settings: {e}")))?;
            if let Ok(mut s) = self.settings.write() {
                *s = next;
            }
            Ok(())
        })
    }
}
