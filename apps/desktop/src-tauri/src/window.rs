//! The main window's close router and every exit path.
//!
//! # Close (the red traffic light, Cmd+W and the app menu all arrive as `CloseRequested`)
//!
//! `lib.rs` calls `prevent_close()` and spawns [`on_close_requested`], the
//! single router ([`route_close`]):
//!
//! | cached phase                      | tray host (extension) | action                        |
//! |-----------------------------------|-----------------------|-------------------------------|
//! | idle, uploads in flight           | yes                   | hide (no toast)               |
//! | idle                              | either                | quit                          |
//! | recording, paused, summarizing    | yes                   | hide (first time: toast, then hide 1500 ms later) |
//! | recording, paused, summarizing    | no (degraded)         | `close-requested` (the phase) → webview modal |
//!
//! An error inside the handler while the phase is not idle hides; while
//! idle the window stays open and the error is logged.
//!
//! # Exit (every path runs `AppCore::shutdown_once`, then exits 0)
//!
//! [`quit`] (the `quit_app` command, the tray's Quit, close when idle),
//! `RunEvent::ExitRequested` ([`exit_request`]), `RunEvent::Exit`
//! ([`on_exit`]) and SIGTERM/SIGINT ([`quit_on_signal`]).

use std::sync::Arc;

use futures_util::{Stream, StreamExt};

use worklens_core::session::Phase;

use crate::core::AppCore;
use crate::ui::UiEvent;

/// The toast of the first hide to the tray (mirrored in `src/copy.ts`).
pub const CLOSE_TOAST: &str = "WorkLens keeps recording in the background";
/// How long the first-hide toast shows before the window goes.
pub const CLOSE_TOAST_MS: u64 = 1_500;
/// The label of the main window (`tauri.conf.json`).
pub const MAIN_WINDOW: &str = "main";

/// What a close request does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    Hide,
    Quit,
    AskStopAndQuit,
}

/// Idle quits (it hides to the tray while uploads are in flight); an active
/// session hides to the tray when there is one, and otherwise asks the
/// webview ("Stop session and quit?").
pub fn route_close(phase: Phase, tray_host: bool, uploading: bool) -> CloseAction {
    match (phase, tray_host) {
        // R10 "uploading": keep the upload's paid request; nothing is lost
        // by quitting (its frames are spilled encrypted), so without a tray
        // it still quits.
        (Phase::Idle, true) if uploading => CloseAction::Hide,
        (Phase::Idle, _) => CloseAction::Quit,
        (Phase::Recording | Phase::Paused | Phase::Summarizing, true) => CloseAction::Hide,
        (Phase::Recording | Phase::Paused | Phase::Summarizing, false) => {
            CloseAction::AskStopAndQuit
        }
    }
}

/// The main window, as the close router and the tray drive it.
pub trait WindowControl: Send + Sync {
    fn hide(&self) -> Result<(), String>;
    /// Shows, unminimises and focuses the window.
    fn show_and_focus(&self) -> Result<(), String>;
    /// Exits the process (through Tauri's `ExitRequested`/`Exit`).
    fn exit(&self, code: i32);
}

/// The close router; the caller already called `prevent_close()`. See the
/// module docs for the table.
pub async fn on_close_requested(core: &Arc<AppCore>, win: Arc<dyn WindowControl>) {
    let (phase, tray_host, uploading) = close_inputs(core).await;
    let action = route_close(phase, tray_host, uploading);
    tracing::info!(
        phase = phase.as_str(),
        tray_host,
        uploading,
        ?action,
        "close requested"
    );
    let outcome = match action {
        // Idle and uploading: no "keeps recording" toast, nothing recorded.
        CloseAction::Hide if phase == Phase::Idle => {
            hide_now(core, win.as_ref());
            Ok(())
        }
        CloseAction::Hide => hide_to_tray(core, win.as_ref()).await,
        CloseAction::AskStopAndQuit => {
            core.ui.emit(UiEvent::CloseRequested(phase.as_str()));
            Ok(())
        }
        CloseAction::Quit => {
            quit(core, win.as_ref()).await;
            Ok(())
        }
    };
    if let Err(code) = outcome {
        if phase == Phase::Idle {
            tracing::warn!(code, "close failed; the window stays open");
        } else {
            tracing::warn!(code, "close failed during a session; hiding");
            hide_now(core, win.as_ref());
        }
    }
}

/// The router's inputs: the cached phase, read as recording while a Start
/// is in flight (its cache refresh has not happened yet), whether there is
/// a tray to hide to, and (idle only) whether uploads are in flight or
/// frames are still held in memory.
async fn close_inputs(core: &AppCore) -> (Phase, bool, bool) {
    let cached = core.cached_phase();
    let phase = if cached == Phase::Idle && core.start_in_flight() {
        Phase::Recording
    } else {
        cached
    };
    let uploading = phase == Phase::Idle
        && (core.session.uploads_in_flight().await > 0 || core.session.memory_frames().await > 0);
    (phase, !core.cached_status().degraded, uploading)
}

/// Hides to the tray. The first time ever (`close_toast_shown` unset) the
/// toast shows, the flag is saved, and [`CLOSE_TOAST_MS`] later the router
/// runs again on the state at that moment (hide; quit if the session ended
/// meanwhile; ask if the tray went away), unless the window was hidden or
/// shown again meanwhile (a second close hides at once). A failed flag
/// save is an error (the caller hides).
async fn hide_to_tray(core: &Arc<AppCore>, win: &dyn WindowControl) -> Result<(), &'static str> {
    if core.settings.get().close_toast_shown {
        hide_now(core, win);
        return Ok(());
    }
    core.save_settings(|s| s.close_toast_shown = true)
        .await
        .map_err(|e| e.code)?;
    core.ui.emit(UiEvent::Toast(CLOSE_TOAST.to_owned()));
    let generation = core.window_gen();
    core.sleeper.sleep_ms(CLOSE_TOAST_MS).await;
    if core.window_gen() == generation {
        let (phase, tray_host, uploading) = close_inputs(core).await;
        match route_close(phase, tray_host, uploading) {
            CloseAction::Hide => hide_now(core, win),
            CloseAction::Quit => {
                tracing::info!("the session ended during the toast: quitting");
                quit(core, win).await;
            }
            CloseAction::AskStopAndQuit => {
                core.ui.emit(UiEvent::CloseRequested(phase.as_str()));
            }
        }
    } else {
        tracing::debug!("delayed hide dropped: the window changed meanwhile");
    }
    Ok(())
}

/// Hides the window and tells the webview (the pulse stops while hidden).
fn hide_now(core: &AppCore, win: &dyn WindowControl) {
    core.bump_window_gen();
    match win.hide() {
        Ok(()) => {
            core.set_window_hidden(true);
            core.ui.emit(UiEvent::WindowHidden(true));
        }
        Err(e) => tracing::warn!(error = %e, code = "window_hide_failed", "window not hidden"),
    }
}

/// Shows and focuses the window (the tray's Open WorkLens, a second
/// launch, the tray going away while hidden).
pub(crate) fn show_now(core: &AppCore, win: &dyn WindowControl) {
    core.bump_window_gen();
    match win.show_and_focus() {
        Ok(()) => {
            core.set_window_hidden(false);
            core.ui.emit(UiEvent::WindowHidden(false));
        }
        Err(e) => tracing::warn!(error = %e, code = "window_show_failed", "window not shown"),
    }
}

/// Shuts the session down, then exits 0. A shutdown error is logged and the
/// exit is still 0. When another exit path is already shutting down, this
/// returns and leaves the exit to it.
pub async fn quit(core: &Arc<AppCore>, win: &dyn WindowControl) {
    if !core.shutdown_once().await {
        tracing::info!("quit: another exit path is shutting down");
        return;
    }
    tracing::info!("quit: exiting");
    win.exit(0);
}

/// What `RunEvent::ExitRequested` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitRequest {
    /// Let the process exit: no core (a startup failure's dialog), or the
    /// shutdown has finished.
    Allow,
    /// `prevent_exit()`: a quit is shutting down and exits when done.
    Wait,
    /// `prevent_exit()`, then [`quit`]: an exit nothing of ours asked for.
    Quit,
}

/// The decision for `RunEvent::ExitRequested`.
pub fn exit_request(core: Option<&AppCore>) -> ExitRequest {
    match core {
        None => ExitRequest::Allow,
        Some(core) => exit_decision(core.is_quitting(), core.is_shut_down()),
    }
}

fn exit_decision(quitting: bool, shut_down: bool) -> ExitRequest {
    match (quitting, shut_down) {
        (_, true) => ExitRequest::Allow,
        (true, false) => ExitRequest::Wait,
        (false, false) => ExitRequest::Quit,
    }
}

/// `RunEvent::Exit`: the last chance; shuts down unless an exit path did.
pub async fn on_exit(core: &AppCore) {
    if core.shutdown_once().await {
        tracing::warn!(
            code = "exit_without_quit",
            "exit without a quit: shut down at the last moment"
        );
    }
}

/// On the first of `signals` (SIGTERM or SIGINT in production), [`quit`]s;
/// a second signal while that quit is still shutting down calls `hard_exit`
/// (production: `std::process::exit(130)`), so a stuck exit can always be
/// forced.
pub async fn quit_on_signal(
    core: Arc<AppCore>,
    win: Arc<dyn WindowControl>,
    mut signals: impl Stream<Item = ()> + Unpin,
    hard_exit: impl FnOnce(),
) {
    if signals.next().await.is_none() {
        return;
    }
    tracing::info!("termination signal: quitting");
    use futures_util::future::{Either, select};
    let quitting = std::pin::pin!(quit(&core, win.as_ref()));
    match select(quitting, signals.next()).await {
        Either::Left(((), _)) => {}
        Either::Right((Some(()), _)) => {
            tracing::warn!(
                code = "second_signal",
                "second termination signal: exiting now"
            );
            hard_exit();
        }
        Either::Right((None, quitting)) => quitting.await,
    }
}

/// Every SIGTERM and SIGINT. Empty when the handlers cannot be installed
/// (logged).
#[cfg(unix)]
pub fn terminate_signals() -> worklens_platform::BoxStream<'static, ()> {
    use futures_util::stream;
    use tokio::signal::unix::{SignalKind, signal};
    match (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) {
        (Ok(term), Ok(int)) => {
            let term = stream::unfold(
                term,
                |mut s| async move { s.recv().await.map(|()| ((), s)) },
            );
            let int = stream::unfold(int, |mut s| async move { s.recv().await.map(|()| ((), s)) });
            Box::pin(stream::select(term, int))
        }
        (Err(e), _) | (_, Err(e)) => {
            tracing::warn!(error = %e, code = "signal_handlers_failed", "signal handlers not installed");
            Box::pin(stream::empty())
        }
    }
}

/// The main window of the running app.
pub struct TauriWindow(pub tauri::AppHandle);

impl TauriWindow {
    fn main(&self) -> Result<tauri::WebviewWindow, String> {
        use tauri::Manager;
        self.0
            .get_webview_window(MAIN_WINDOW)
            .ok_or_else(|| "no main window".to_owned())
    }
}

impl WindowControl for TauriWindow {
    fn hide(&self) -> Result<(), String> {
        self.main()?.hide().map_err(|e| e.to_string())
    }
    fn show_and_focus(&self) -> Result<(), String> {
        let w = self.main()?;
        w.unminimize().map_err(|e| e.to_string())?;
        w.show().map_err(|e| e.to_string())?;
        w.set_focus().map_err(|e| e.to_string())
    }
    fn exit(&self, code: i32) {
        self.0.exit(code);
    }
}

/// `Builder::on_window_event`: every close of the main window goes to
/// [`on_close_requested`] (before launch finished there is no core and the
/// close goes through).
pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    use tauri::Manager;
    let tauri::WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let Some(core) = window.try_state::<Arc<AppCore>>() else {
        return;
    };
    api.prevent_close();
    let core = core.inner().clone();
    let win: Arc<dyn WindowControl> = Arc::new(TauriWindow(window.app_handle().clone()));
    tauri::async_runtime::spawn(async move { on_close_requested(&core, win).await });
}

/// `App::run`'s callback: `ExitRequested` and `Exit` (see [`exit_request`]
/// and [`on_exit`]).
pub fn on_run_event(app: &tauri::AppHandle, event: tauri::RunEvent) {
    use tauri::Manager;
    let core = || app.try_state::<Arc<AppCore>>().map(|s| s.inner().clone());
    match event {
        tauri::RunEvent::ExitRequested { api, code, .. } => {
            let core = core();
            match exit_request(core.as_deref()) {
                ExitRequest::Allow => {}
                ExitRequest::Wait => api.prevent_exit(),
                ExitRequest::Quit => {
                    api.prevent_exit();
                    tracing::info!(?code, "exit requested: quitting first");
                    if let Some(core) = core {
                        let win = TauriWindow(app.clone());
                        tauri::async_runtime::spawn(async move { quit(&core, &win).await });
                    }
                }
            }
        }
        tauri::RunEvent::Exit => {
            if let Some(core) = core() {
                tauri::async_runtime::block_on(on_exit(&core));
            }
            worklens_core::telemetry::flush_logs();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use worklens_platform::PlatformEvent;

    use super::*;
    use crate::commands::session;
    use crate::testing::{FakeWindow, NeverLlm, T0, TestCore, eventually, settle};

    async fn toast_already_shown(t: &TestCore) {
        t.core
            .save_settings(|s| s.close_toast_shown = true)
            .await
            .expect("flag");
    }

    async fn recording() -> TestCore {
        let t = TestCore::build();
        session::start_session(&t.core).await.expect("start");
        t
    }

    fn win(t: &TestCore) -> (Arc<FakeWindow>, Arc<dyn WindowControl>) {
        let w = FakeWindow::watching(&t.core);
        let dyn_w: Arc<dyn WindowControl> = w.clone();
        (w, dyn_w)
    }

    #[test]
    fn close_toast_is_mirrored_in_copy_ts() {
        let copy_ts = include_str!("../../src/copy.ts");
        assert!(
            copy_ts.contains(CLOSE_TOAST),
            "copy.ts lacks {CLOSE_TOAST:?}"
        );
    }

    #[test]
    fn route_close_table() {
        use CloseAction::*;
        for (phase, tray_host, uploading, want) in [
            (Phase::Idle, true, false, Quit),
            (Phase::Idle, false, false, Quit),
            // R10 "uploading": idle with frames still in memory.
            (Phase::Idle, true, true, Hide),
            (Phase::Idle, false, true, Quit),
            (Phase::Recording, true, false, Hide),
            (Phase::Recording, false, false, AskStopAndQuit),
            (Phase::Paused, true, false, Hide),
            (Phase::Paused, false, false, AskStopAndQuit),
            (Phase::Summarizing, true, false, Hide),
            (Phase::Summarizing, false, false, AskStopAndQuit),
        ] {
            assert_eq!(
                route_close(phase, tray_host, uploading),
                want,
                "{phase:?} {tray_host} {uploading}"
            );
        }
    }

    #[tokio::test]
    async fn close_while_recording_hides_and_quit_never_runs() {
        let t = recording().await;
        toast_already_shown(&t).await;
        let (w, dyn_w) = win(&t);
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(w.hides(), 1);
        assert_eq!(t.sink.window_hidden(), vec![true]);
        assert!(w.exits().is_empty(), "never quits");
        assert!(!t.core.is_quitting());
        assert_eq!(t.core.refresh_status().await.phase, "recording");
    }

    #[tokio::test]
    async fn close_while_summarizing_hides() {
        let t = recording().await;
        toast_already_shown(&t).await;
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        let today = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &today, T0)
            .await
            .expect("manual task");
        session::stop_and_summarize(&t.core).await.expect("stop");
        assert!(eventually(|| never.requests() == 1).await);
        assert_eq!(t.core.cached_phase(), Phase::Summarizing);
        let (w, dyn_w) = win(&t);
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(w.hides(), 1);
        assert!(w.exits().is_empty());
        settle().await;
        assert!(t.sink.summaries().is_empty(), "the Stop keeps running");
    }

    #[tokio::test]
    async fn close_when_idle_quits_after_shutdown() {
        let t = TestCore::build();
        let (w, dyn_w) = win(&t);
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(w.exits(), vec![(0, true)], "exit 0, after the shutdown");
        assert_eq!(w.hides(), 0);
        assert!(t.core.is_quitting());
    }

    #[tokio::test]
    async fn close_while_degraded_and_recording_asks() {
        let t = recording().await;
        toast_already_shown(&t).await;
        crate::pumps::run_platform_events(
            t.core.clone(),
            Box::pin(futures_util::stream::iter(vec![
                PlatformEvent::ExtensionGone,
            ])),
        )
        .await;
        assert!(t.core.cached_status().degraded);
        t.sink.clear();
        let (w, dyn_w) = win(&t);
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(t.sink.events(), vec![UiEvent::CloseRequested("recording")]);
        assert_eq!((w.hides(), w.shows()), (0, 0), "window untouched");
        assert!(w.exits().is_empty());
        assert!(!t.core.is_quitting());
    }

    #[tokio::test]
    async fn close_while_summarizing_without_a_tray_asks_with_the_phase() {
        let t = recording().await;
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        let today = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &today, T0)
            .await
            .expect("manual task");
        session::stop_and_summarize(&t.core).await.expect("stop");
        assert!(eventually(|| never.requests() == 1).await);
        crate::pumps::run_platform_events(
            t.core.clone(),
            Box::pin(futures_util::stream::iter(vec![
                PlatformEvent::ExtensionGone,
            ])),
        )
        .await;
        t.sink.clear();
        let (w, dyn_w) = win(&t);
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(
            t.sink.events(),
            vec![UiEvent::CloseRequested("summarizing")],
            "the modal says quitting cancels the summary"
        );
        assert_eq!((w.hides(), w.shows()), (0, 0));
    }

    #[tokio::test]
    async fn close_while_idle_with_uploads_in_flight_hides_then_quits_once_they_settle() {
        use worklens_core::llm::error::LlmError;
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("worklens.db");
        let fake = Arc::new(crate::testing::FakePlatform::new());
        crate::testing::record_one_frame_and_exit(&path, &fake).await;
        let rig = crate::testing::Rig::over(
            worklens_core::store::Store::open(&path).expect("store"),
            fake,
        );
        // The launch retry's upload waits until released.
        let held = Arc::new(crate::testing::HeldLlm::new(rig.llm.clone()));
        for _ in 0..2 {
            rig.llm.push_complete(Err(LlmError::BadJson("fake".into())));
        }
        rig.parts.llm.set(Some(held.clone()));
        let t = rig.launch().await;
        let session = t.core.session.clone();
        assert!(
            crate::testing::eventually_async(|| {
                let session = session.clone();
                async move { session.uploads_in_flight().await > 0 }
            })
            .await,
            "uploading"
        );
        assert_eq!(t.core.cached_phase(), Phase::Idle);
        let (w, dyn_w) = win(&t);
        on_close_requested(&t.core, dyn_w.clone()).await;
        assert_eq!(w.hides(), 1, "hidden like a recording");
        assert!(w.exits().is_empty(), "not quit with frames in memory");
        assert!(t.sink.toasts().is_empty(), "no \"keeps recording\" toast");
        assert!(!t.core.settings.get().close_toast_shown);

        held.release();
        assert!(
            crate::testing::eventually_async(|| {
                let session = session.clone();
                async move { session.uploads_in_flight().await == 0 }
            })
            .await,
            "the upload settled"
        );
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(w.exits(), vec![(0, true)], "then a close quits");
    }

    #[tokio::test]
    async fn close_right_after_start_hides() {
        let t = TestCore::build();
        toast_already_shown(&t).await;
        let (w, dyn_w) = win(&t);
        session::start_session(&t.core).await.expect("start");
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(w.hides(), 1, "hidden, never quit");
        assert!(w.exits().is_empty());
        assert!(!t.core.is_quitting());
    }

    #[tokio::test]
    async fn first_hide_shows_the_toast_once_then_hides() {
        let t = recording().await;
        let (w, dyn_w) = win(&t);
        let core = t.core.clone();
        let first = tokio::spawn({
            let dyn_w = dyn_w.clone();
            async move { on_close_requested(&core, dyn_w).await }
        });
        assert!(eventually(|| !t.sink.toasts().is_empty()).await);
        assert_eq!(t.sink.toasts(), vec![CLOSE_TOAST.to_string()]);
        assert!(t.core.settings.get().close_toast_shown, "flag saved");
        let stored = t
            .core
            .session
            .with_store(worklens_core::settings::load)
            .await
            .expect("load");
        assert!(stored.close_toast_shown, "flag stored");
        settle().await;
        assert_eq!(w.hides(), 0, "the toast shows before the window goes");
        t.timer.advance_ms(CLOSE_TOAST_MS as i64 - 1);
        settle().await;
        assert_eq!(w.hides(), 0);
        t.timer.advance_ms(1);
        first.await.expect("first close");
        assert_eq!(w.hides(), 1);
        assert_eq!(t.sink.window_hidden(), vec![true]);

        // Opened again from the tray, closed again: no toast this time.
        show_now(&t.core, w.as_ref());
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(w.hides(), 2, "hidden at once");
        assert_eq!(t.sink.toasts().len(), 1, "the toast showed once");
    }

    #[tokio::test]
    async fn a_second_close_during_the_toast_hides_at_once() {
        let t = recording().await;
        let (w, dyn_w) = win(&t);
        let core = t.core.clone();
        let first = tokio::spawn({
            let dyn_w = dyn_w.clone();
            async move { on_close_requested(&core, dyn_w).await }
        });
        assert!(eventually(|| !t.sink.toasts().is_empty()).await);
        settle().await;
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(w.hides(), 1, "the second close hides at once");
        t.timer.advance_ms(CLOSE_TOAST_MS as i64);
        first.await.expect("first close");
        assert_eq!(w.hides(), 1, "the delayed hide is dropped");
        assert_eq!(t.sink.window_hidden(), vec![true]);
        assert_eq!(t.sink.toasts().len(), 1);
    }

    #[tokio::test]
    async fn close_handler_error_while_recording_hides() {
        let t = recording().await;
        // The flag save fails: the settings in memory no longer validate,
        // so `save_settings` returns an error before anything is stored.
        let mut broken = t.core.settings.get();
        broken.capture_period_s = 5;
        t.core.settings.replace(broken);
        let (w, dyn_w) = win(&t);
        on_close_requested(&t.core, dyn_w).await;
        assert_eq!(w.hides(), 1, "still hidden");
        assert_eq!(t.sink.window_hidden(), vec![true]);
        assert!(w.exits().is_empty());
        assert!(!t.core.is_quitting());
    }

    #[tokio::test]
    async fn quit_while_recording_closes_the_session_then_exits_zero() {
        let t = recording().await;
        let (w, _) = win(&t);
        quit(&t.core, w.as_ref()).await;
        assert_eq!(w.exits(), vec![(0, true)]);
        assert!(t.core.is_quitting(), "the poll and timers end");
        assert_eq!(
            t.core.session.status().await.phase,
            Phase::Idle,
            "the recording ended"
        );
    }

    #[tokio::test]
    async fn quit_cancels_a_running_stop() {
        let t = recording().await;
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        let today = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &today, T0)
            .await
            .expect("manual task");
        session::stop_and_summarize(&t.core).await.expect("stop");
        assert!(eventually(|| never.requests() == 1).await);
        let (w, _) = win(&t);
        quit(&t.core, w.as_ref()).await;
        assert_eq!(w.exits(), vec![(0, true)]);
        assert!(eventually(|| !t.sink.summaries().is_empty()).await);
        assert_eq!(t.sink.summaries()[0].outcome, "cancelled");
    }

    #[tokio::test]
    async fn every_exit_path_shuts_down_once() {
        let t = recording().await;
        let (w, _) = win(&t);
        assert_eq!(exit_request(None), ExitRequest::Allow, "startup failure");
        assert_eq!(
            exit_request(Some(&t.core)),
            ExitRequest::Quit,
            "an exit we did not ask for"
        );
        // Two quits at once (tray Quit and the command): one shutdown, one exit.
        tokio::join!(quit(&t.core, w.as_ref()), quit(&t.core, w.as_ref()));
        assert_eq!(w.exits(), vec![(0, true)]);
        assert_eq!(exit_request(Some(&t.core)), ExitRequest::Allow);
        on_exit(&t.core).await;
        assert!(!t.core.shutdown_once().await, "already shut down");
        assert_eq!(w.exits().len(), 1);
    }

    #[test]
    fn exit_decision_table() {
        use ExitRequest::*;
        for (quitting, shut_down, want) in [
            (false, false, Quit),
            (true, false, Wait),
            (true, true, Allow),
        ] {
            assert_eq!(
                exit_decision(quitting, shut_down),
                want,
                "{quitting} {shut_down}"
            );
        }
    }

    #[tokio::test]
    async fn on_exit_shuts_down_when_no_quit_ran() {
        let t = recording().await;
        on_exit(&t.core).await;
        assert!(t.core.is_shut_down());
        assert_eq!(t.core.session.status().await.phase, Phase::Idle);
    }

    #[tokio::test]
    async fn signal_quits_after_shutdown() {
        let t = recording().await;
        let (w, dyn_w) = win(&t);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let hard = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = hard.clone();
        let task = tokio::spawn(quit_on_signal(
            t.core.clone(),
            dyn_w,
            signal_stream(rx),
            move || flag.store(true, std::sync::atomic::Ordering::SeqCst),
        ));
        settle().await;
        assert!(w.exits().is_empty(), "nothing before the signal");
        assert!(!t.core.is_quitting());
        tx.send(()).expect("signal");
        task.await.expect("signal task");
        assert_eq!(w.exits(), vec![(0, true)]);
        assert!(!hard.load(std::sync::atomic::Ordering::SeqCst));
    }

    fn signal_stream(
        rx: tokio::sync::mpsc::UnboundedReceiver<()>,
    ) -> worklens_platform::BoxStream<'static, ()> {
        Box::pin(futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|v| (v, rx))
        }))
    }

    #[tokio::test]
    async fn a_hanging_shutdown_exits_after_the_ceiling() {
        // Idle and never started: the shutdown asks the keystore for the
        // frame key, and the keystore never answers.
        let t = TestCore::build();
        t.platform.counting_keystore().set_held(true);
        let (w, _) = win(&t);
        let core = t.core.clone();
        let w2 = w.clone();
        let task = tokio::spawn(async move { quit(&core, w2.as_ref()).await });
        assert!(eventually(|| t.platform.counting_keystore().gets() == 1).await);
        settle().await;
        t.timer
            .advance_ms(crate::core::SHUTDOWN_CEILING_MS as i64 - 1);
        settle().await;
        assert!(w.exits().is_empty(), "still waiting for the shutdown");
        t.timer.advance_ms(1);
        assert!(
            eventually(|| !w.exits().is_empty()).await,
            "the ceiling ends the wait"
        );
        assert_eq!(w.exits(), vec![(0, true)], "exit 0 at the ceiling");
        t.platform.counting_keystore().set_held(false);
        task.await.expect("quit");
    }

    #[tokio::test]
    async fn a_second_signal_exits_at_once() {
        let t = TestCore::build();
        t.platform.counting_keystore().set_held(true);
        let (w, dyn_w) = win(&t);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let hard = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = hard.clone();
        let task = tokio::spawn(quit_on_signal(
            t.core.clone(),
            dyn_w,
            signal_stream(rx),
            move || flag.store(true, std::sync::atomic::Ordering::SeqCst),
        ));
        tx.send(()).expect("first signal");
        assert!(eventually(|| t.platform.counting_keystore().gets() == 1).await);
        settle().await;
        assert!(
            t.core.is_quitting() && !t.core.is_shut_down(),
            "shutting down"
        );
        assert!(!hard.load(std::sync::atomic::Ordering::SeqCst));
        tx.send(()).expect("second signal");
        assert!(
            eventually(|| hard.load(std::sync::atomic::Ordering::SeqCst)).await,
            "the second signal ends the process"
        );
        assert!(w.exits().is_empty(), "not through the orderly exit");
        t.platform.counting_keystore().set_held(false);
        task.abort();
    }

    #[tokio::test]
    async fn close_during_an_in_flight_start_hides() {
        let t = TestCore::build();
        toast_already_shown(&t).await;
        // The start waits on the keystore for the frame key.
        t.platform.counting_keystore().set_held(true);
        let core = t.core.clone();
        let start = tokio::spawn(async move { session::start_session(&core).await });
        assert!(eventually(|| t.platform.counting_keystore().gets() == 1).await);
        assert_eq!(
            t.core.cached_phase(),
            Phase::Idle,
            "the cache is not refreshed yet"
        );
        let (w, dyn_w) = win(&t);
        let core = t.core.clone();
        let close = tokio::spawn(async move { on_close_requested(&core, dyn_w).await });
        assert!(eventually(|| w.hides() > 0 || t.core.is_quitting()).await);
        assert_eq!(w.hides(), 1, "hidden, never quit");
        assert!(w.exits().is_empty());
        assert!(!t.core.is_quitting());
        close.await.expect("close");
        t.platform.counting_keystore().set_held(false);
        start.await.expect("join").expect("start");
        assert_eq!(t.core.refresh_status().await.phase, "recording");
    }

    #[tokio::test]
    async fn the_delayed_hide_follows_the_router_when_the_session_ended() {
        let t = recording().await;
        let (w, dyn_w) = win(&t);
        let core = t.core.clone();
        let first = tokio::spawn({
            let dyn_w = dyn_w.clone();
            async move { on_close_requested(&core, dyn_w).await }
        });
        assert!(eventually(|| !t.sink.toasts().is_empty()).await);
        session::stop_and_summarize(&t.core).await.expect("stop");
        assert!(eventually(|| t.core.cached_phase() == Phase::Idle).await);
        t.timer.advance_ms(CLOSE_TOAST_MS as i64);
        first.await.expect("first close");
        assert_eq!(w.hides(), 0, "idle by then: not hidden");
        assert_eq!(w.exits(), vec![(0, true)], "the idle rule: quit");
    }
}
