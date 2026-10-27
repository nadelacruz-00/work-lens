//! The GNOME tray (the WorkLens Shell extension's panel button): its state
//! from the session, and its menu actions.
//!
//! The state is pushed by `pumps::run_poll` through [`sync_tray`] whenever it
//! changes, again after the extension re-pairs, and again on the next poll
//! when the tray did not take it; the recording label counts whole minutes,
//! so it changes at most once a minute. Tray actions arrive on `Platform::tray_actions` and are
//! handled one at a time by [`run_tray`].

use std::sync::Arc;

use futures_util::StreamExt;
use worklens_core::time::Millis;
use worklens_platform::{BoxStream, TrayAction, TrayState};

use crate::core::AppCore;
use crate::ui::SessionView;
use crate::window::WindowControl;
use crate::zone::Zone;

/// The panel labels (mirrored in `src/copy.ts` as `tray`).
pub const TRAY_RECORDING: &str = "WorkLens · Recording";
pub const TRAY_PAUSED: &str = "WorkLens · Paused";
pub const TRAY_PAUSED_UNTIL: &str = "WorkLens · Paused until";
pub const TRAY_SUMMARISING: &str = "WorkLens · Summarising";

/// The longest the poll waits for `set_tray` (a hung gnome-shell).
pub const SET_TRAY_TIMEOUT_MS: u64 = 2_000;

/// The tray state of `view` at `now_ms`; `zone` formats "Paused until HH:MM".
pub fn tray_state(view: &SessionView, now_ms: Millis, zone: &Zone) -> TrayState {
    let capped = !view.capture_paused.is_empty();
    match view.phase {
        "recording" | "paused" if capped => TrayState::Degraded,
        "recording" => TrayState::Recording {
            label: match view.started_at_ms {
                Some(at) => format!("{TRAY_RECORDING} {}", elapsed(now_ms - at)),
                None => TRAY_RECORDING.to_owned(),
            },
        },
        "summarizing" => TrayState::Recording {
            label: TRAY_SUMMARISING.to_owned(),
        },
        "paused" => TrayState::Paused {
            label: match view.paused_until_ms {
                Some(until) => format!("{TRAY_PAUSED_UNTIL} {}", zone.hhmm(until)),
                None => TRAY_PAUSED.to_owned(),
            },
        },
        _ => TrayState::Idle,
    }
}

/// Whole minutes only ("0m" in the first minute), so the label changes at
/// most once a minute.
fn elapsed(ms: Millis) -> String {
    const MIN: Millis = 60_000;
    let whole = ms.max(0) / MIN * MIN;
    if whole == 0 {
        "0m".to_owned()
    } else {
        worklens_core::format::format(whole)
    }
}

/// What the poll last pushed to the tray, and for which tray generation.
#[derive(Debug, Default)]
pub struct TrayPush {
    /// The last state the tray took; `None` until one is taken.
    pub last: Option<TrayState>,
    generation: u64,
}

/// Pushes the tray state when it differs from the last one the tray took,
/// or when the tray was re-armed since (`AppCore::rearm_tray`: the extension
/// paired again and shows its default until told). A push the tray did not
/// take (no tray, the extension gone or unpaired) is not recorded, so the
/// next poll tries again. Waits at most [`SET_TRAY_TIMEOUT_MS`] so a hung
/// gnome-shell cannot stall the poll (and the notices it keeps current).
pub async fn sync_tray(core: &AppCore, push: &mut TrayPush) {
    let generation = core.tray_generation();
    if push.generation != generation {
        push.generation = generation;
        push.last = None;
    }
    let next = tray_state(&core.cached_status(), core.clock.now_ms(), &core.zone);
    if push.last.as_ref() == Some(&next) {
        return;
    }
    use futures_util::future::{Either, select};
    let answer = {
        let attempt = std::pin::pin!(core.platform.set_tray(&next));
        match select(attempt, core.sleeper.sleep_ms(SET_TRAY_TIMEOUT_MS)).await {
            Either::Left((delivered, _)) => Some(delivered),
            Either::Right(_) => None,
        }
    };
    match answer {
        Some(true) => push.last = Some(next),
        Some(false) => {
            tracing::debug!("the tray did not take the state; the next poll pushes it again");
        }
        None => tracing::warn!(
            code = "tray_timeout",
            timeout_ms = SET_TRAY_TIMEOUT_MS,
            "the panel did not answer"
        ),
    }
}

/// Handles tray actions until the stream ends.
pub async fn run_tray(
    core: Arc<AppCore>,
    mut actions: BoxStream<'static, TrayAction>,
    win: Arc<dyn WindowControl>,
) {
    while let Some(action) = actions.next().await {
        tracing::info!(?action, "tray action");
        on_tray_action(&core, win.as_ref(), action).await;
    }
    tracing::info!("tray action stream ended");
}

async fn on_tray_action(core: &Arc<AppCore>, win: &dyn WindowControl, action: TrayAction) {
    use worklens_core::session::Phase;

    use crate::commands::session;
    let result = match action {
        TrayAction::PauseResume => match core.refresh_status().await.phase {
            // The resume's browser resync comes from `pumps::watch_phase`.
            "recording" => session::pause_session(core, None).await.map(drop),
            "paused" => session::resume_session(core).await.map(drop),
            _ => Ok(()),
        },
        TrayAction::StopSummarize => {
            if matches!(core.cached_phase(), Phase::Recording | Phase::Paused) {
                session::stop_and_summarize(core).await.map(drop)
            } else {
                Ok(())
            }
        }
        TrayAction::Open => {
            crate::window::show_now(core, win);
            Ok(())
        }
        TrayAction::Quit => {
            crate::window::quit(core, win).await;
            Ok(())
        }
    };
    if let Err(e) = result {
        tracing::warn!(?action, code = e.code, "tray action failed");
    }
}

#[cfg(test)]
mod tests {
    use worklens_core::session::Phase;
    use worklens_platform::Platform;

    use super::*;
    use crate::commands::session;
    use crate::testing::{FakeWindow, MIN, T0, TestCore, eventually, settle};

    fn utc() -> Zone {
        Zone::Fixed(chrono::FixedOffset::east_opt(0).expect("utc"))
    }

    fn view(phase: &'static str) -> SessionView {
        SessionView {
            rev: 1,
            phase,
            session_id: Some(1),
            started_at_ms: Some(T0),
            paused_until_ms: None,
            away: None,
            capture_paused: Vec::new(),
            degraded: false,
            linking: false,
        }
    }

    fn recording_label(s: &str) -> TrayState {
        TrayState::Recording { label: s.into() }
    }

    #[test]
    fn tray_labels_are_mirrored_in_copy_ts() {
        let copy_ts = include_str!("../../src/copy.ts");
        // The constants, and the templates built from them.
        assert_eq!(
            [
                TRAY_RECORDING,
                TRAY_PAUSED,
                TRAY_PAUSED_UNTIL,
                TRAY_SUMMARISING
            ],
            [
                "WorkLens · Recording",
                "WorkLens · Paused",
                "WorkLens · Paused until",
                "WorkLens · Summarising"
            ]
        );
        for label in [
            "\"WorkLens · Recording\"",
            "\"WorkLens · Recording {elapsed}\"",
            "\"WorkLens · Paused\"",
            "\"WorkLens · Paused until {time}\"",
            "\"WorkLens · Summarising\"",
        ] {
            assert!(copy_ts.contains(label), "copy.ts lacks {label}");
        }
    }

    #[test]
    fn tray_state_labels_and_degraded() {
        let z = utc();
        let idle = SessionView {
            session_id: None,
            started_at_ms: None,
            ..view("idle")
        };
        assert_eq!(tray_state(&idle, T0, &z), TrayState::Idle);

        let rec = view("recording");
        let at = |ms: i64| tray_state(&rec, T0 + ms, &z);
        assert_eq!(at(30_000), recording_label("WorkLens · Recording 0m"));
        assert_eq!(
            at(5 * MIN + 59_000),
            recording_label("WorkLens · Recording 5m")
        );
        assert_eq!(
            at(134 * MIN + 59_000),
            recording_label("WorkLens · Recording 2h 14m")
        );
        assert_eq!(at(120 * MIN), recording_label("WorkLens · Recording 2h"));

        assert_eq!(
            tray_state(&view("summarizing"), T0, &z),
            recording_label("WorkLens · Summarising")
        );
        assert_eq!(
            tray_state(&view("paused"), T0, &z),
            TrayState::Paused {
                label: "WorkLens · Paused".into()
            }
        );
        let until = SessionView {
            paused_until_ms: Some(T0 + 90 * MIN),
            ..view("paused")
        };
        assert_eq!(
            tray_state(&until, T0, &z),
            TrayState::Paused {
                label: "WorkLens · Paused until 09:30".into()
            }
        );

        for phase in ["recording", "paused"] {
            let capped = SessionView {
                capture_paused: vec!["keystore_locked"],
                ..view(phase)
            };
            assert_eq!(tray_state(&capped, T0, &z), TrayState::Degraded, "{phase}");
        }
        let summarising_capped = SessionView {
            capture_paused: vec!["disk_full"],
            ..view("summarizing")
        };
        assert_eq!(
            tray_state(&summarising_capped, T0, &z),
            recording_label("WorkLens · Summarising")
        );
    }

    #[tokio::test]
    async fn tray_actions_dispatch() {
        use TrayAction::*;
        let t = TestCore::build();
        tokio::spawn(crate::pumps::watch_phase(t.core.clone()));
        let w = FakeWindow::watching(&t.core);
        let dyn_w: Arc<dyn WindowControl> = w.clone();
        tokio::spawn(run_tray(t.core.clone(), t.platform.tray_actions(), dyn_w));

        // Idle: Pause/Resume does nothing.
        t.platform.send_tray(PauseResume);
        settle().await;
        assert_eq!(t.core.refresh_status().await.phase, "idle");

        session::start_session(&t.core).await.expect("start");
        settle().await;
        let resyncs = t.host.resyncs();
        t.platform.send_tray(PauseResume);
        assert!(eventually(|| t.core.cached_status().phase == "paused").await);
        t.platform.send_tray(PauseResume);
        assert!(eventually(|| t.core.cached_status().phase == "recording").await);
        assert!(
            eventually(|| t.host.resyncs() == resyncs + 1).await,
            "resume resyncs"
        );

        t.platform.send_tray(StopSummarize);
        assert!(eventually(|| !t.sink.summaries().is_empty()).await);
        assert_eq!(t.sink.summaries()[0].source, "stop");
        assert!(eventually(|| t.core.cached_phase() == Phase::Idle).await);

        t.sink.clear();
        t.platform.send_tray(Open);
        assert!(eventually(|| w.shows() == 1).await);
        assert!(eventually(|| t.sink.window_hidden() == vec![false]).await);

        t.platform.send_tray(Quit);
        assert!(eventually(|| !w.exits().is_empty()).await);
        assert_eq!(w.exits(), vec![(0, true)], "exit 0 after the shutdown");
    }

    #[tokio::test]
    async fn a_hung_set_tray_times_out_after_two_seconds() {
        let t = TestCore::build();
        t.platform.set_tray_hangs(true);
        let core = t.core.clone();
        let task = tokio::spawn(async move {
            let mut push = TrayPush::default();
            sync_tray(&core, &mut push).await;
            push.last
        });
        assert!(eventually(|| t.platform.tray_states().len() == 1).await);
        settle().await;
        t.timer.advance_ms(SET_TRAY_TIMEOUT_MS as i64 - 1);
        settle().await;
        assert!(!task.is_finished(), "still waiting");
        t.timer.advance_ms(1);
        assert!(
            eventually(|| task.is_finished()).await,
            "returns at the timeout"
        );
        let last = task.await.expect("sync_tray");
        assert_eq!(last, None, "not recorded as pushed: the next poll retries");
        t.platform.set_tray_hangs(false);
        let mut push = TrayPush::default();
        sync_tray(&t.core, &mut push).await;
        assert_eq!(push.last, Some(TrayState::Idle));
    }

    #[tokio::test]
    async fn the_tray_is_pushed_again_after_the_extension_re_pairs() {
        let t = TestCore::build();
        session::start_session(&t.core).await.expect("start");
        let mut push = TrayPush::default();
        sync_tray(&t.core, &mut push).await;
        sync_tray(&t.core, &mut push).await;
        let rec = recording_label("WorkLens · Recording 0m");
        assert_eq!(t.platform.tray_states(), vec![rec.clone()], "pushed once");
        // The extension restarts: it comes back showing its default (idle).
        crate::pumps::tests::feed(
            &t,
            vec![
                worklens_platform::PlatformEvent::ExtensionGone,
                worklens_platform::PlatformEvent::ExtensionBack,
                worklens_platform::PlatformEvent::Link(worklens_platform::LinkStatus::Paired),
            ],
        )
        .await;
        sync_tray(&t.core, &mut push).await;
        assert_eq!(
            t.platform.tray_states(),
            vec![rec.clone(), rec.clone()],
            "the same state, pushed again to the new extension"
        );
        sync_tray(&t.core, &mut push).await;
        assert_eq!(t.platform.tray_states().len(), 2, "then only on changes");
    }

    #[tokio::test]
    async fn a_push_the_tray_did_not_take_is_tried_again() {
        let t = TestCore::build();
        t.platform.set_tray_refuses(true);
        let mut push = TrayPush::default();
        sync_tray(&t.core, &mut push).await;
        sync_tray(&t.core, &mut push).await;
        assert_eq!(
            t.platform.tray_states(),
            vec![TrayState::Idle, TrayState::Idle],
            "tried on every poll"
        );
        t.platform.set_tray_refuses(false);
        sync_tray(&t.core, &mut push).await;
        sync_tray(&t.core, &mut push).await;
        assert_eq!(t.platform.tray_states().len(), 3, "taken once, then quiet");
    }

    #[tokio::test]
    async fn the_poll_pushes_the_tray_state_when_it_changes() {
        let t = TestCore::build();
        let poll = tokio::spawn(crate::pumps::run_poll(t.core.clone()));
        assert!(eventually(|| t.platform.tray_states() == vec![TrayState::Idle]).await);
        session::start_session(&t.core).await.expect("start");
        settle().await;
        t.timer.advance_ms(crate::pumps::POLL_MS as i64);
        let first = recording_label("WorkLens · Recording 0m");
        assert!(eventually(|| t.platform.tray_states().last() == Some(&first)).await);
        settle().await;
        t.timer.advance_ms(crate::pumps::POLL_MS as i64);
        settle().await;
        assert_eq!(
            t.platform.tray_states().len(),
            2,
            "unchanged: not pushed again"
        );
        t.clock.set_ms(T0 + MIN);
        t.timer.advance_ms(crate::pumps::POLL_MS as i64);
        let next = recording_label("WorkLens · Recording 1m");
        assert!(eventually(|| t.platform.tray_states().last() == Some(&next)).await);
        assert!(t.core.shutdown_once().await);
        t.timer.advance_ms(crate::pumps::POLL_MS as i64);
        poll.await.expect("the poll ends once quitting");
    }
}
