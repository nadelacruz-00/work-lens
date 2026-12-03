//! The macOS menu-bar item: the tray the GNOME panel button used to be.
//!
//! [`wrap`] puts a [`MenuBarPlatform`] around the backend. It owns
//! `set_tray` and `tray_actions`, and passes every other call through. If
//! the item cannot be built, the backend is returned as it is: no tray,
//! and closing the window then quits (the `window.rs` rules).

use std::sync::{Arc, Mutex};

use tauri::AppHandle;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use worklens_core::BoxFuture;
use worklens_platform::{
    BoxStream, Capabilities, CaptureError, CaptureRequest, CapturedFrame, ExtensionSettings,
    ExtensionSettingsPatch, Keystore, Platform, PlatformEvent, TrayAction, TrayState,
};

/// The menu labels (the GNOME panel menu's, mirrored in `src/copy.ts` as
/// `menubar`).
pub const MENU_PAUSE: &str = "Pause";
pub const MENU_RESUME: &str = "Resume";
pub const MENU_STOP: &str = "Stop & Summarize";
pub const MENU_OPEN: &str = "Open WorkLens";
pub const MENU_QUIT: &str = "Quit";
pub const STATE_IDLE: &str = "WorkLens · Idle";
pub const STATE_DEGRADED: &str = "WorkLens · Degraded";

/// The template icon of a state (`tools/icons/make_icons.py`): black with
/// alpha, so macOS tints it for the light and dark menu bar.
pub fn icon_png(state: &TrayState) -> &'static [u8] {
    match state {
        TrayState::Idle => include_bytes!("../icons/menubar-idle.png"),
        TrayState::Recording { .. } => include_bytes!("../icons/menubar-recording.png"),
        TrayState::Paused { .. } => include_bytes!("../icons/menubar-paused.png"),
        TrayState::Degraded => include_bytes!("../icons/menubar-degraded.png"),
    }
}

fn icon(state: &TrayState) -> tauri::Result<tauri::image::Image<'static>> {
    tauri::image::Image::from_bytes(icon_png(state))
}

/// What the menu shows for a state.
#[derive(Debug, PartialEq, Eq)]
pub struct MenuModel<'a> {
    pub status: &'a str,
    pub pause: &'static str,
    pub pause_enabled: bool,
    pub stop_enabled: bool,
}

pub fn menu_model(state: &TrayState) -> MenuModel<'_> {
    match state {
        TrayState::Idle => MenuModel {
            status: STATE_IDLE,
            pause: MENU_PAUSE,
            pause_enabled: false,
            stop_enabled: false,
        },
        TrayState::Recording { label } => MenuModel {
            status: label,
            pause: MENU_PAUSE,
            pause_enabled: true,
            stop_enabled: true,
        },
        TrayState::Paused { label } => MenuModel {
            status: label,
            pause: MENU_RESUME,
            pause_enabled: true,
            stop_enabled: true,
        },
        TrayState::Degraded => MenuModel {
            status: STATE_DEGRADED,
            pause: MENU_PAUSE,
            pause_enabled: true,
            stop_enabled: true,
        },
    }
}

/// The menu item id of an action, and back.
pub fn action_of(id: &str) -> Option<TrayAction> {
    match id {
        "pause_resume" => Some(TrayAction::PauseResume),
        "stop_summarize" => Some(TrayAction::StopSummarize),
        "open" => Some(TrayAction::Open),
        "quit" => Some(TrayAction::Quit),
        _ => None,
    }
}

struct Bar {
    // Kept alive: the item goes away when the handle drops.
    _tray: TrayIcon,
    status: MenuItem<tauri::Wry>,
    pause: MenuItem<tauri::Wry>,
    stop: MenuItem<tauri::Wry>,
}

impl Bar {
    fn show(&self, state: &TrayState) -> tauri::Result<()> {
        let m = menu_model(state);
        self.status.set_text(m.status)?;
        self.pause.set_text(m.pause)?;
        self.pause.set_enabled(m.pause_enabled)?;
        self.stop.set_enabled(m.stop_enabled)?;
        self._tray.set_tooltip(Some(m.status))?;
        self._tray.set_icon(Some(icon(state)?))?;
        self._tray.set_icon_as_template(true)?;
        Ok(())
    }
}

pub struct MenuBarPlatform {
    inner: Arc<dyn Platform>,
    bar: Bar,
    actions: Mutex<Option<UnboundedReceiver<TrayAction>>>,
}

fn build(app: &AppHandle) -> tauri::Result<(Bar, UnboundedReceiver<TrayAction>)> {
    let status = MenuItem::with_id(app, "status", STATE_IDLE, false, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause_resume", MENU_PAUSE, false, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop_summarize", MENU_STOP, false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", MENU_OPEN, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", MENU_QUIT, true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&status, &sep, &pause, &stop, &open, &sep2, &quit])?;
    let (tx, rx) = unbounded_channel();
    let mut builder = TrayIconBuilder::with_id("worklens")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .tooltip(STATE_IDLE)
        .on_menu_event(move |_app, event| {
            if let Some(action) = action_of(event.id().as_ref()) {
                let _ = tx.send(action);
            }
        });
    builder = builder.icon(icon(&TrayState::Idle)?).icon_as_template(true);
    let tray = builder.build(app)?;
    Ok((
        Bar {
            _tray: tray,
            status,
            pause,
            stop,
        },
        rx,
    ))
}

/// `inner` with the menu-bar item as its tray, or `inner` alone when the
/// item cannot be built.
pub fn wrap(app: &AppHandle, inner: Arc<dyn Platform>) -> Arc<dyn Platform> {
    match build(app) {
        Ok((bar, rx)) => Arc::new(MenuBarPlatform {
            inner,
            bar,
            actions: Mutex::new(Some(rx)),
        }),
        Err(e) => {
            tracing::warn!(code = "menubar_failed", error = %e, "no menu-bar item");
            inner
        }
    }
}

struct RxStream(UnboundedReceiver<TrayAction>);

impl futures_util::Stream for RxStream {
    type Item = TrayAction;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<TrayAction>> {
        self.0.poll_recv(cx)
    }
}

impl Platform for MenuBarPlatform {
    fn events(&self) -> BoxStream<'static, PlatformEvent> {
        self.inner.events()
    }

    fn capture_focused<'a>(
        &'a self,
        req: CaptureRequest,
    ) -> BoxFuture<'a, Result<CapturedFrame, CaptureError>> {
        self.inner.capture_focused(req)
    }

    fn pick_window<'a>(&'a self) -> BoxFuture<'a, Result<String, CaptureError>> {
        self.inner.pick_window()
    }

    fn keystore(&self) -> &dyn Keystore {
        self.inner.keystore()
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn set_tray<'a>(&'a self, state: &'a TrayState) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            match self.bar.show(state) {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(code = "menubar_update_failed", error = %e, "menu-bar item not updated");
                    false
                }
            }
        })
    }

    fn tray_actions(&self) -> BoxStream<'static, TrayAction> {
        let rx = self.actions.lock().ok().and_then(|mut g| g.take());
        match rx {
            Some(rx) => Box::pin(RxStream(rx)),
            None => {
                let (_, rx) = unbounded_channel();
                Box::pin(RxStream(rx))
            }
        }
    }

    fn relink(&self) -> BoxFuture<'_, ()> {
        self.inner.relink()
    }

    fn extension_settings(&self) -> BoxFuture<'_, Result<ExtensionSettings, CaptureError>> {
        self.inner.extension_settings()
    }

    fn set_extension_settings<'a>(
        &'a self,
        patch: &'a ExtensionSettingsPatch,
    ) -> BoxFuture<'a, Result<(), CaptureError>> {
        self.inner.set_extension_settings(patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_follows_the_state() {
        let idle = menu_model(&TrayState::Idle);
        assert_eq!(
            (idle.status, idle.pause_enabled, idle.stop_enabled),
            (STATE_IDLE, false, false)
        );
        let rec = TrayState::Recording {
            label: "WorkLens · Recording 1h 5m".into(),
        };
        let m = menu_model(&rec);
        assert_eq!(
            (m.status, m.pause, m.pause_enabled),
            ("WorkLens · Recording 1h 5m", MENU_PAUSE, true)
        );
        let paused = TrayState::Paused {
            label: "WorkLens · Paused".into(),
        };
        assert_eq!(menu_model(&paused).pause, MENU_RESUME);
        assert_eq!(menu_model(&TrayState::Degraded).status, STATE_DEGRADED);
    }

    #[test]
    fn every_state_has_a_template_icon_that_decodes() {
        for state in [
            TrayState::Idle,
            TrayState::Recording { label: "x".into() },
            TrayState::Paused { label: "x".into() },
            TrayState::Degraded,
        ] {
            let img = icon(&state).expect("png");
            assert_eq!((img.width(), img.height()), (36, 36));
            // Template images are black: only alpha carries the shape.
            assert!(img.rgba().chunks(4).all(|p| p[..3] == [0, 0, 0]));
        }
    }

    #[test]
    fn menu_ids_map_to_actions() {
        assert_eq!(action_of("pause_resume"), Some(TrayAction::PauseResume));
        assert_eq!(action_of("stop_summarize"), Some(TrayAction::StopSummarize));
        assert_eq!(action_of("open"), Some(TrayAction::Open));
        assert_eq!(action_of("quit"), Some(TrayAction::Quit));
        assert_eq!(action_of("status"), None);
    }

    #[test]
    fn menu_labels_are_mirrored_in_copy_ts() {
        let copy_ts = include_str!("../../src/copy.ts");
        for s in [
            MENU_PAUSE,
            MENU_RESUME,
            MENU_STOP,
            MENU_OPEN,
            MENU_QUIT,
            STATE_IDLE,
            STATE_DEGRADED,
        ] {
            assert!(
                copy_ts.contains(&format!("\"{s}\"")),
                "{s} missing from copy.ts"
            );
        }
    }
}
