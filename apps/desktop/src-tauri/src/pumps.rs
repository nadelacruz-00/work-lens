//! The event pumps: platform events, browser hosts (IPC) and the 2 s poll.
//!
//! Each pump is the single consumer of its stream and handles one event at
//! a time, so a change (the helper flag, a focus) is applied before the
//! next event is read. Errors are logged by code; a full disk raises the
//! `DiskFull` notice. Logs never carry titles, URLs or tokens.

use std::sync::Arc;

use futures_util::StreamExt;
use worklens_core::capture::frames::FrameNotice;
use worklens_core::events::ShellFocus;
use worklens_platform::{BoxStream, LinkStatus, PlatformEvent, SessionSignal};

use crate::adapter::{nothing_focused, session_signal, shell_focus};
use crate::core::AppCore;
use crate::notices::map::{map_frame_notice, sync_frames_waiting};
use crate::notices::sources::sync_status_notices;
use crate::notices::{Condition, NoticePayload};

/// How often [`run_poll`] runs.
pub const POLL_MS: u64 = 2_000;
/// How long "Checking permissions…" waits for the first link.
pub const LINKING_MS: u64 = 2_000;

/// Applies platform events to the session until the stream ends.
pub async fn run_platform_events(
    core: Arc<AppCore>,
    mut events: BoxStream<'static, PlatformEvent>,
) {
    while let Some(event) = events.next().await {
        on_platform_event(&core, event).await;
    }
    tracing::info!("platform event stream ended");
}

async fn focus(core: &AppCore, f: ShellFocus) {
    if let Err(e) = core.session.on_focus(f).await {
        core.session_error("focus", &e).await;
    }
}

/// The last focus again, dated now (after unlock, activity, wake and a
/// re-pair: the shell does not re-announce it).
async fn replay_last_focus(core: &AppCore) {
    if let Some(last) = core.last_focus() {
        let now = core.clock.now_ms();
        focus(core, ShellFocus { ts_ms: now, ..last }).await;
    }
}

/// The tray (the extension) went away while the window was hidden to it:
/// shows the window, so the Degraded banner is visible and a close asks
/// instead of hiding to a tray that is not there.
fn show_if_stranded(core: &AppCore) {
    if core.degraded()
        && core.window_hidden()
        && let Some(win) = core.window()
    {
        tracing::info!("the tray went away while the window was hidden: showing it");
        crate::window::show_now(core, win.as_ref());
    }
}

async fn on_platform_event(core: &AppCore, event: PlatformEvent) {
    let tray_link_changed = matches!(event, PlatformEvent::ExtensionGone | PlatformEvent::Link(_));
    match event {
        PlatformEvent::Focus(f) => {
            let f = shell_focus(&f);
            core.remember_focus(f.clone());
            focus(core, f).await;
        }
        PlatformEvent::Session(s) => {
            let now = core.clock.now_ms();
            if let Err(e) = core.session.on_session_signal(session_signal(s), now).await {
                core.session_error("session signal", &e).await;
            }
            if matches!(
                s,
                SessionSignal::Unlocked | SessionSignal::Active | SessionSignal::Wake
            ) {
                replay_last_focus(core).await;
                core.request_resync();
            }
        }
        PlatformEvent::ExtensionGone => {
            tracing::warn!(code = "extension_gone", "extension gone");
            core.end_linking();
            let now = core.clock.now_ms();
            focus(core, nothing_focused(now)).await;
            core.set_degraded(true);
            core.notices
                .set(Condition::Extension, NoticePayload::extension("gone"));
        }
        PlatformEvent::ExtensionBack => tracing::info!("extension back"),
        PlatformEvent::Link(link) => {
            tracing::info!(?link, "extension link");
            core.end_linking();
            core.recompute_degraded();
            match link {
                LinkStatus::Paired => {
                    // Focus works, but capture can still be off (no Screen
                    // Recording permission): keep that notice up.
                    if core.platform.capabilities().capture {
                        core.notices.clear(Condition::Extension);
                    } else {
                        core.notices.set(
                            Condition::Extension,
                            NoticePayload::extension("unsupported"),
                        );
                    }
                    core.rearm_tray();
                    // The extension's hidden apps are the persistent list:
                    // a hidden browser's events stay dropped after a restart.
                    crate::commands::privacy::sync_hidden_apps(core).await;
                    replay_last_focus(core).await;
                }
                LinkStatus::NotPaired => {
                    core.notices
                        .set(Condition::Extension, NoticePayload::extension("not_paired"));
                }
                LinkStatus::TooOld { need, found } => {
                    core.notices.set(
                        Condition::Extension,
                        NoticePayload::Extension {
                            state: "too_old",
                            need: Some(need),
                            found: Some(found),
                        },
                    );
                }
            }
        }
    }
    core.refresh_status().await;
    if tray_link_changed {
        show_if_stranded(core);
    }
}

/// Applies browser-host events until the stream ends (single consumer).
#[cfg(unix)]
pub async fn run_ipc(
    core: Arc<AppCore>,
    mut incoming: BoxStream<'static, worklens_platform::ipc::IpcEvent>,
) {
    while let Some(event) = incoming.next().await {
        on_ipc_event(&core, event).await;
    }
    tracing::info!("browser host stream ended");
}

#[cfg(unix)]
async fn on_ipc_event(core: &AppCore, event: worklens_platform::ipc::IpcEvent) {
    use worklens_core::events::browser::BrowserOutcome;
    use worklens_platform::ipc::{IpcEvent, RejectReason};

    use crate::adapter::extension_message;

    let helper_changed = |connected: bool| async move {
        if let Err(e) = core.session.set_helper_connected(connected).await {
            core.session_error("helper connected", &e).await;
        }
    };
    match event {
        IpcEvent::Connected {
            conn,
            host,
            buffered,
        } => {
            tracing::info!(
                conn,
                buffered,
                browser = %host.browser,
                host_version = %host.host_version,
                "browser host connected"
            );
            let outdated = host.host_version != env!("CARGO_PKG_VERSION");
            let connected = core.helper_connected(conn, host.browser, outdated);
            sync_helper_outdated(core);
            helper_changed(connected).await;
            emit_pairing(core).await;
        }
        IpcEvent::Disconnected { conn } => {
            tracing::info!(conn, "browser host disconnected");
            let connected = core.helper_disconnected(conn);
            sync_helper_outdated(core);
            helper_changed(connected).await;
            emit_pairing(core).await;
        }
        IpcEvent::Rejected {
            reason: RejectReason::Protocol { protocol, .. },
        } => {
            tracing::warn!(
                protocol,
                code = "host_protocol_mismatch",
                "browser host refused: other protocol"
            );
            core.helper_rejected();
            sync_helper_outdated(core);
        }
        IpcEvent::ShowRequested => {
            tracing::info!("a second launch asked to show the window");
            if let Some(win) = core.window() {
                crate::window::show_now(core, win.as_ref());
            }
        }
        IpcEvent::Message { conn, message } => {
            let Some(msg) = extension_message(&message) else {
                tracing::debug!(conn, "browser message without profile or token dropped");
                return;
            };
            match core.session.on_extension(msg).await {
                Ok(Some(BrowserOutcome::PairingRequest { .. })) => emit_pairing(core).await,
                Ok(Some(BrowserOutcome::WrongBrowser { profile })) => {
                    if core.note_wrong_browser(profile) {
                        emit_pairing(core).await;
                    }
                }
                Ok(_) => {}
                Err(e) => core.session_error("browser message", &e).await,
            }
        }
    }
}

/// `HelperOutdated` from the live connections (`AppCore::helper_outdated`).
#[cfg(unix)]
fn sync_helper_outdated(core: &AppCore) {
    if core.helper_outdated() {
        core.notices
            .set(Condition::HelperOutdated, NoticePayload::None);
    } else {
        core.notices.clear(Condition::HelperOutdated);
    }
}

#[cfg(unix)]
async fn emit_pairing(core: &AppCore) {
    if let Err(e) = core.emit_pairing().await {
        tracing::warn!(code = e.code, "pairing state not emitted");
    }
}

/// The kind of a frame notice, for logs.
fn notice_kind(n: &FrameNotice) -> &'static str {
    match n {
        FrameNotice::Spilled { .. } => "spilled",
        FrameNotice::FramesLost { .. } => "frames_lost",
        FrameNotice::SummarisingStopped { .. } => "summarising_stopped",
        FrameNotice::BatchError { .. } => "batch_error",
        FrameNotice::Capture { .. } => "capture",
        FrameNotice::FrameNotStored { .. } => "frame_not_stored",
        FrameNotice::DiskFull => "disk_full",
    }
}

/// One poll: drains the session's notices (pull-only) into conditions,
/// recounts the waiting frames and refreshes the status. Once the app is
/// quitting, no step calls into the (shutting-down) session.
pub async fn poll_once(core: &AppCore) {
    if core.is_quitting() {
        return;
    }
    for n in core.session.take_notices().await {
        tracing::debug!(notice = notice_kind(&n), "frame notice");
        map_frame_notice(core, &n).await;
    }
    if core.is_quitting() {
        return;
    }
    sync_frames_waiting(core).await;
    if core.is_quitting() {
        return;
    }
    core.refresh_status().await;
    if core.is_quitting() {
        return;
    }
    sync_status_notices(core).await;
}

/// Polls between spending-cap checks (60 s).
const CAP_CHECK_POLLS: u64 = 60_000 / POLL_MS;

/// [`crate::costs::check_spend_cap`], a failure only logged.
pub(crate) async fn cap_check(core: &AppCore) {
    if let Err(e) = crate::costs::check_spend_cap(core).await {
        tracing::warn!(code = e.code, "spending cap not checked");
    }
}

/// Every 2 s: [`poll_once`], then the tray state when it changed
/// (`tray::sync_tray`), until the app quits.
pub async fn run_poll(core: Arc<AppCore>) {
    let mut tray = crate::tray::TrayPush::default();
    crate::tray::sync_tray(&core, &mut tray).await;
    let mut polls: u64 = 0;
    while !core.is_quitting() {
        // The spending cap is checked at launch and then every minute.
        if polls.is_multiple_of(CAP_CHECK_POLLS) {
            cap_check(&core).await;
        }
        polls += 1;
        core.sleeper.sleep_ms(POLL_MS).await;
        if core.is_quitting() {
            break;
        }
        poll_once(&core).await;
        if core.is_quitting() {
            break;
        }
        crate::tray::sync_tray(&core, &mut tray).await;
    }
}

/// Watches the session phase (subscribed before the future is returned):
/// asks the browser hosts to resync on every Paused → Recording, and
/// refreshes the status on every change.
///
/// The watch keeps only the newest phase, so a quick Recording → Paused →
/// Recording can arrive as Recording → Recording with a change flagged:
/// that is a resume too. (A Stop then Start this fast resyncs once more
/// than needed, which is harmless.)
pub fn watch_phase(core: Arc<AppCore>) -> impl std::future::Future<Output = ()> + Send {
    use worklens_core::session::Phase;
    let mut rx = core.session.watch_phase();
    async move {
        let mut prev = *rx.borrow_and_update();
        while rx.changed().await.is_ok() {
            let now = *rx.borrow_and_update();
            if now == Phase::Recording && matches!(prev, Phase::Paused | Phase::Recording) {
                tracing::info!("recording resumed: browser hosts resync");
                core.request_resync();
            }
            prev = now;
            core.refresh_status().await;
        }
    }
}

/// Ends "Checking permissions…" after 2 s if no link arrived first.
pub async fn run_linking_timeout(core: Arc<AppCore>) {
    core.sleeper.sleep_ms(LINKING_MS).await;
    if core.end_linking() {
        tracing::info!("no extension link within 2 s");
        core.refresh_status().await;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use futures_util::stream;
    use worklens_platform::{Capabilities, FocusEvent, LinkStatus, SessionSignal};

    use super::*;
    use crate::commands::session;
    use crate::notices::{Condition, NoticePayload};
    use crate::testing::{MIN, T0, TestCore};

    pub(crate) fn focus_at(class: &str, title: &str, window: u64, ts_ms: i64) -> PlatformEvent {
        PlatformEvent::Focus(FocusEvent {
            wm_class: Some(class.into()),
            title: Some(title.into()),
            pid: None,
            window_id: Some(window),
            hidden: false,
            hidden_reason: None,
            ts_ms,
        })
    }

    pub(crate) async fn feed(t: &TestCore, events: Vec<PlatformEvent>) {
        run_platform_events(t.core.clone(), Box::pin(stream::iter(events))).await;
    }

    async fn recording() -> TestCore {
        let t = TestCore::build();
        session::start_session(&t.core).await.expect("start");
        t
    }

    const ALL: Capabilities = Capabilities {
        focus: true,
        capture: true,
        picker: true,
    };

    #[tokio::test]
    async fn focus_events_reach_the_session() {
        let t = recording().await;
        feed(&t, vec![focus_at("code", "main.rs - Project B", 17, T0)]).await;
        t.at_minute(5);
        let timeline = t.timeline().await;
        assert!(
            timeline.contains("08:00\u{2013}08:05  code  main.rs - Project B"),
            "{timeline}"
        );
    }

    #[tokio::test]
    async fn unlock_active_and_wake_replay_the_last_focus_and_resync() {
        use SessionSignal as S;
        for (away, back) in [
            (S::Locked, S::Unlocked),
            (S::Idle, S::Active),
            (S::Sleep, S::Wake),
        ] {
            let t = recording().await;
            assert_eq!(t.host.resyncs(), 1, "start resyncs");
            feed(&t, vec![focus_at("code", "main.rs", 17, T0)]).await;
            t.at_minute(5);
            feed(&t, vec![PlatformEvent::Session(away)]).await;
            t.at_minute(10);
            feed(&t, vec![PlatformEvent::Session(back)]).await;
            assert_eq!(t.host.resyncs(), 2, "{back:?} resyncs once");
            t.at_minute(12);
            let timeline = t.timeline().await;
            assert!(
                timeline.contains("08:00\u{2013}08:05  code  main.rs"),
                "{back:?}: {timeline}"
            );
            assert!(
                timeline.contains("08:10\u{2013}08:12  code  main.rs"),
                "{back:?} replays the focus dated now: {timeline}"
            );
        }
    }

    #[tokio::test]
    async fn wake_replays_the_last_focus() {
        let t = recording().await;
        feed(&t, vec![focus_at("code", "main.rs", 17, T0)]).await;
        t.at_minute(2);
        session::pause_session(&t.core, Some(T0 + 10 * MIN))
            .await
            .expect("pause");
        t.at_minute(5);
        feed(&t, vec![PlatformEvent::Session(SessionSignal::Sleep)]).await;
        // Suspended past the pause's end: its timer never fired.
        t.at_minute(30);
        feed(&t, vec![PlatformEvent::Session(SessionSignal::Wake)]).await;
        assert_eq!(t.core.cached_status().phase, "recording");
        t.at_minute(31);
        let timeline = t.timeline().await;
        assert!(
            timeline.contains("08:30\u{2013}08:31  code  main.rs"),
            "work time restarts at the wake: {timeline}"
        );
    }

    #[tokio::test]
    async fn extension_gone_then_back_closes_then_replays_focus() {
        let t = recording().await;
        feed(&t, vec![focus_at("code", "main.rs", 17, T0)]).await;
        t.at_minute(5);
        t.platform.set_capabilities(Capabilities::default());
        feed(&t, vec![PlatformEvent::ExtensionGone]).await;
        assert_eq!(
            t.core.notices.payload(Condition::Extension),
            Some(NoticePayload::extension("gone"))
        );
        assert!(t.core.cached_status().degraded);
        t.at_minute(10);
        t.platform.set_capabilities(ALL);
        feed(
            &t,
            vec![
                PlatformEvent::ExtensionBack,
                PlatformEvent::Link(LinkStatus::Paired),
            ],
        )
        .await;
        assert!(!t.core.notices.is_active(Condition::Extension));
        let last = t.sink.notices().pop().expect("a notice change");
        assert_eq!((last.id, last.active), (Condition::Extension, false));
        assert!(!t.core.cached_status().degraded);
        t.at_minute(12);
        let timeline = t.timeline().await;
        assert!(
            timeline.contains("08:00\u{2013}08:05  code  main.rs"),
            "closed when the extension left: {timeline}"
        );
        assert!(
            timeline.contains("08:10\u{2013}08:12  code  main.rs"),
            "replayed on return: {timeline}"
        );
    }

    /// Recording, its window hidden to the tray (the toast already shown).
    async fn hidden_while_recording() -> (TestCore, Arc<crate::testing::FakeWindow>) {
        let t = recording().await;
        t.core
            .save_settings(|s| s.close_toast_shown = true)
            .await
            .expect("flag");
        let w = crate::testing::FakeWindow::watching(&t.core);
        t.core.install_window(w.clone());
        crate::window::on_close_requested(&t.core, w.clone()).await;
        assert_eq!(w.hides(), 1, "hidden to the tray");
        (t, w)
    }

    #[tokio::test]
    async fn a_hidden_window_comes_back_when_the_extension_goes() {
        let (t, w) = hidden_while_recording().await;
        t.platform.set_capabilities(Capabilities::default());
        feed(&t, vec![PlatformEvent::ExtensionGone]).await;
        assert_eq!(w.shows(), 1, "shown once");
        assert_eq!(t.sink.window_hidden(), vec![true, false]);
        // Another loss while it is shown does not show it again.
        feed(&t, vec![PlatformEvent::ExtensionGone]).await;
        assert_eq!(w.shows(), 1);
        // And a close now asks instead of hiding to a tray that is gone.
        t.sink.clear();
        crate::window::on_close_requested(&t.core, w.clone()).await;
        assert_eq!(w.hides(), 1, "not hidden again");
        assert_eq!(
            t.sink.events(),
            vec![crate::ui::UiEvent::CloseRequested("recording")]
        );
    }

    #[tokio::test]
    async fn a_hidden_window_comes_back_on_a_link_that_leaves_the_shell_degraded() {
        for link in [
            LinkStatus::NotPaired,
            LinkStatus::TooOld { need: 3, found: 2 },
        ] {
            let (t, w) = hidden_while_recording().await;
            t.platform.set_capabilities(Capabilities::default());
            feed(&t, vec![PlatformEvent::Link(link)]).await;
            assert_eq!(w.shows(), 1, "{link:?}");
            assert_eq!(t.sink.window_hidden(), vec![true, false], "{link:?}");
        }
        // A link that pairs leaves the window hidden.
        let (t, w) = hidden_while_recording().await;
        feed(&t, vec![PlatformEvent::Link(LinkStatus::Paired)]).await;
        assert_eq!(w.shows(), 0);
        assert_eq!(t.sink.window_hidden(), vec![true]);
    }

    #[tokio::test]
    async fn a_paired_link_without_capture_keeps_the_degraded_notice() {
        let t = TestCore::build();
        t.platform.set_capabilities(Capabilities {
            focus: true,
            capture: false,
            picker: false,
        });
        feed(&t, vec![PlatformEvent::Link(LinkStatus::Paired)]).await;
        assert!(t.core.cached_status().degraded);
        assert_eq!(
            t.core.notices.payload(Condition::Extension),
            Some(NoticePayload::extension("unsupported"))
        );
        t.platform.set_capabilities(Capabilities {
            focus: true,
            capture: true,
            picker: false,
        });
        feed(&t, vec![PlatformEvent::Link(LinkStatus::Paired)]).await;
        assert!(!t.core.cached_status().degraded);
        assert_eq!(t.core.notices.payload(Condition::Extension), None);
    }

    #[tokio::test]
    async fn link_states_map_to_extension_notices() {
        let t = TestCore::build();
        assert!(t.core.cached_status().linking);
        feed(&t, vec![PlatformEvent::Link(LinkStatus::NotPaired)]).await;
        assert_eq!(
            t.core.notices.payload(Condition::Extension),
            Some(NoticePayload::extension("not_paired"))
        );
        assert!(
            !t.core.cached_status().linking,
            "the first link ends linking"
        );
        feed(
            &t,
            vec![PlatformEvent::Link(LinkStatus::TooOld {
                need: 3,
                found: 2,
            })],
        )
        .await;
        assert_eq!(
            t.core.notices.payload(Condition::Extension),
            Some(NoticePayload::Extension {
                state: "too_old",
                need: Some(3),
                found: Some(2)
            })
        );
        feed(&t, vec![PlatformEvent::Link(LinkStatus::Paired)]).await;
        assert!(!t.core.notices.is_active(Condition::Extension));
    }

    #[tokio::test]
    async fn timed_pause_end_requests_resync() {
        let t = TestCore::build();
        tokio::spawn(watch_phase(t.core.clone()));
        session::start_session(&t.core).await.expect("start");
        crate::testing::settle().await;
        let before = t.host.resyncs();
        session::pause_session(&t.core, Some(T0 + 10 * MIN))
            .await
            .expect("pause");
        crate::testing::settle().await;
        assert_eq!(t.host.resyncs(), before, "pausing does not resync");
        t.timer.advance_ms(10 * MIN);
        assert!(
            crate::testing::eventually(|| t.host.resyncs() == before + 1).await,
            "the timer's resume resyncs, without any poll"
        );
        assert!(crate::testing::eventually(|| t.core.cached_status().phase == "recording").await);
        crate::testing::settle().await;
        assert_eq!(t.host.resyncs(), before + 1);
    }

    #[tokio::test]
    async fn poll_does_not_touch_a_session_that_is_shutting_down() {
        // Never started: the shutdown waits on the keystore for the frame key.
        let t = TestCore::build();
        t.platform.counting_keystore().set_held(true);
        let core = t.core.clone();
        let shutdown = tokio::spawn(async move { core.shutdown_once().await });
        assert!(crate::testing::eventually(|| t.core.is_quitting()).await);
        // A change a poll would publish.
        t.core.end_linking();
        t.sink.clear();
        poll_once(&t.core).await;
        assert!(t.sink.events().is_empty(), "{:?}", t.sink.events());
        t.platform.counting_keystore().set_held(false);
        assert!(shutdown.await.expect("join"));
    }

    #[tokio::test]
    async fn linking_ends_after_two_seconds_without_a_link() {
        let t = TestCore::build();
        let task = tokio::spawn(run_linking_timeout(t.core.clone()));
        crate::testing::settle().await;
        t.timer.advance_ms(1_999);
        crate::testing::settle().await;
        assert!(t.core.cached_status().linking);
        t.timer.advance_ms(1);
        task.await.expect("timeout task");
        assert!(!t.core.cached_status().linking);
        assert!(!t.sink.sessions().last().expect("emitted").linking);
    }

    #[cfg(unix)]
    mod ipc {
        use worklens_core::browser_protocol::{Focus, WireToken};
        use worklens_platform::ipc::{BrowserEvent, HostInfo, HostMessage, IpcEvent, RejectReason};

        use super::*;

        const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        fn host(browser: &str, version: &str) -> HostInfo {
            HostInfo {
                host_version: version.into(),
                protocol: 1,
                browser: browser.into(),
            }
        }

        fn connected(conn: u64, browser: &str) -> IpcEvent {
            connected_v(conn, browser, env!("CARGO_PKG_VERSION"))
        }

        fn connected_v(conn: u64, browser: &str, version: &str) -> IpcEvent {
            IpcEvent::Connected {
                conn,
                host: host(browser, version),
                buffered: 0,
            }
        }

        pub(crate) fn focus_message(conn: u64, profile: &str, token: &str) -> IpcEvent {
            IpcEvent::Message {
                conn,
                message: HostMessage {
                    host: host("firefox", env!("CARGO_PKG_VERSION")),
                    event: BrowserEvent::Focus(Focus {
                        profile: Some(profile.into()),
                        token: Some(WireToken::new(token)),
                        url: Some("https://example.com/private?q=1".into()),
                        title: Some("Docs".into()),
                        ts: T0,
                    }),
                },
            }
        }

        pub(crate) async fn feed_ipc(t: &TestCore, events: Vec<IpcEvent>) {
            run_ipc(t.core.clone(), Box::pin(stream::iter(events))).await;
        }

        #[tokio::test]
        async fn ipc_connections_drive_helper_connected() {
            let t = recording().await;
            feed_ipc(
                &t,
                vec![
                    connected(1, "firefox"),
                    connected(2, "chrome"),
                    IpcEvent::Disconnected { conn: 1 },
                ],
            )
            .await;
            assert_eq!(
                t.sink
                    .pairings()
                    .last()
                    .expect("pairing")
                    .connected_browsers,
                vec!["chrome".to_string()]
            );
            // One host still connected: the browser window waits for its
            // extension's event instead of being denied.
            feed(
                &t,
                vec![focus_at("firefox", "Docs — Mozilla Firefox", 21, T0)],
            )
            .await;
            t.at_minute(1);
            let timeline = t.timeline().await;
            assert!(!timeline.contains("Hidden"), "{timeline}");

            feed_ipc(&t, vec![IpcEvent::Disconnected { conn: 2 }]).await;
            assert!(
                t.sink
                    .pairings()
                    .last()
                    .expect("pairing")
                    .connected_browsers
                    .is_empty()
            );
            feed(
                &t,
                vec![focus_at("firefox", "Mail — Mozilla Firefox", 22, T0 + MIN)],
            )
            .await;
            t.at_minute(2);
            let timeline = t.timeline().await;
            assert!(
                timeline.contains("08:01\u{2013}08:02  Hidden"),
                "helper_offline denies the next browser window: {timeline}"
            );
        }

        #[tokio::test]
        async fn a_show_request_shows_the_window() {
            let t = recording().await;
            // Before launch installed a window: nothing to show, no harm.
            feed_ipc(&t, vec![IpcEvent::ShowRequested]).await;
            assert!(t.sink.window_hidden().is_empty());
            let w = crate::testing::FakeWindow::watching(&t.core);
            t.core.install_window(w.clone());
            feed_ipc(&t, vec![IpcEvent::ShowRequested]).await;
            assert_eq!(w.shows(), 1);
            assert_eq!(t.sink.window_hidden(), vec![false]);
        }

        #[tokio::test]
        async fn unknown_token_emits_pairing_state() {
            let t = TestCore::build();
            feed_ipc(
                &t,
                vec![connected(1, "firefox"), focus_message(1, "Work", TOKEN)],
            )
            .await;
            let state = t.sink.pairings().pop().expect("pairing emitted");
            assert_eq!(state.pending.len(), 1);
            assert_eq!(state.pending[0].name, "Work");
            assert_eq!(state.pending[0].browser, "firefox");
            assert!(state.pending[0].supported);
            let json = serde_json::to_string(&state).expect("json");
            assert!(!json.contains("token"), "{json}");
            assert!(!json.contains(TOKEN), "{json}");
        }

        #[tokio::test]
        async fn helper_outdated_follows_the_live_outdated_hosts() {
            let t = TestCore::build();
            let outdated = |t: &TestCore| {
                t.sink
                    .notices()
                    .into_iter()
                    .filter(|n| n.id == Condition::HelperOutdated)
                    .map(|n| n.active)
                    .collect::<Vec<_>>()
            };
            feed_ipc(&t, vec![connected_v(1, "firefox", "0.0.1")]).await;
            assert!(t.core.notices.is_active(Condition::HelperOutdated));
            // An up-to-date host does not clear it while an outdated one is
            // still connected.
            feed_ipc(&t, vec![connected(2, "chrome")]).await;
            assert!(t.core.notices.is_active(Condition::HelperOutdated));
            // The outdated host leaves: nothing outdated is connected.
            feed_ipc(&t, vec![IpcEvent::Disconnected { conn: 1 }]).await;
            assert!(!t.core.notices.is_active(Condition::HelperOutdated));
            assert_eq!(outdated(&t), vec![true, false]);
            // Two outdated hosts: cleared only when both are gone.
            feed_ipc(
                &t,
                vec![
                    connected_v(3, "firefox", "0.0.1"),
                    connected_v(4, "zen", "0.0.2"),
                    IpcEvent::Disconnected { conn: 3 },
                ],
            )
            .await;
            assert!(t.core.notices.is_active(Condition::HelperOutdated));
            feed_ipc(&t, vec![IpcEvent::Disconnected { conn: 4 }]).await;
            assert!(!t.core.notices.is_active(Condition::HelperOutdated));
            assert_eq!(
                outdated(&t),
                vec![true, false, true, false],
                "de-duplicated"
            );
        }

        #[tokio::test]
        async fn a_host_of_another_protocol_is_outdated_until_a_current_one_connects() {
            let t = TestCore::build();
            feed_ipc(
                &t,
                vec![IpcEvent::Rejected {
                    reason: RejectReason::Protocol {
                        protocol: 9,
                        host_version: "9.0.0".into(),
                        browser: "firefox".into(),
                    },
                }],
            )
            .await;
            assert!(t.core.notices.is_active(Condition::HelperOutdated));
            // An outdated host coming and going does not end it.
            feed_ipc(
                &t,
                vec![
                    connected_v(1, "chrome", "0.0.1"),
                    IpcEvent::Disconnected { conn: 1 },
                ],
            )
            .await;
            assert!(t.core.notices.is_active(Condition::HelperOutdated));
            feed_ipc(&t, vec![connected(2, "firefox")]).await;
            assert!(!t.core.notices.is_active(Condition::HelperOutdated));
        }
    }
}
