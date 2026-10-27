//! Session commands: plain functions over `AppCore` (the Tauri wrappers in
//! `commands/mod.rs` only extract the state and call these). Each command
//! refreshes the status cache before it returns.

use std::sync::Arc;

use worklens_core::reports::cost;
use worklens_core::session::{Phase, SummaryOutcome};

use crate::core::AppCore;
use crate::error::{CommandError, llm_error_code};
use crate::notices::Condition;
use crate::ui::{HeaderInfo, PairingState, SessionView, SummaryEvent, UiEvent};
use crate::window::WindowControl;

pub async fn get_status(core: &AppCore) -> Result<SessionView, CommandError> {
    Ok(core.refresh_status().await)
}

/// Once the app is quitting, Start, Pause, Resume and Stop are refused: a
/// session opened (or a Stop begun) during the exit's shutdown would be left
/// open.
pub(crate) fn refuse_while_quitting(core: &AppCore) -> Result<(), CommandError> {
    if core.is_quitting() {
        tracing::info!("session command refused: quitting");
        return Err(CommandError::new("invalid_transition"));
    }
    Ok(())
}

/// Refused with `degraded` while the platform has no focus events. A
/// running Regenerate is cancelled first (core also drops a result that
/// finishes after the phase changed).
pub async fn start_session(core: &AppCore) -> Result<SessionView, CommandError> {
    refuse_while_quitting(core)?;
    if !core.platform.capabilities().focus {
        return Err(CommandError::new("degraded"));
    }
    if core.cancel_regenerate().is_some() {
        tracing::info!("start: regenerate cancelled");
    }
    // In flight until the cache below is refreshed: a close meanwhile
    // hides instead of quitting (window::on_close_requested).
    let _in_flight = core.begin_start();
    let at = core.clock.now_ms();
    core.session.start().await?;
    // A fallback armed for a batch of an earlier recording ends with it.
    core.sender.clear_fallback();
    core.notices.clear(Condition::CaptureCap);
    core.note_started(at);
    core.request_resync();
    Ok(core.refresh_status().await)
}

pub async fn pause_session(
    core: &AppCore,
    until_ms: Option<i64>,
) -> Result<SessionView, CommandError> {
    refuse_while_quitting(core)?;
    let result = core.session.pause(until_ms).await;
    let view = core.refresh_status().await;
    result?;
    Ok(view)
}

/// The browser-host resync for every Paused → Recording (this one, a timed
/// pause's own end) comes from `pumps::watch_phase`, so it happens once.
pub async fn resume_session(core: &AppCore) -> Result<SessionView, CommandError> {
    refuse_while_quitting(core)?;
    core.session.resume().await?;
    Ok(core.refresh_status().await)
}

/// The `SummaryEvent` of a Stop's (`source` "stop") or a Regenerate's
/// ("regenerate") outcome.
pub(crate) fn summary_event(
    source: &'static str,
    outcome: &Result<SummaryOutcome, worklens_core::session::SessionError>,
) -> SummaryEvent {
    let (outcome, draft_id, error) = match outcome {
        Ok(SummaryOutcome::Drafted(d)) => ("drafted", Some(d.id), None),
        Ok(SummaryOutcome::NothingRecorded) => ("nothing", None, None),
        Ok(SummaryOutcome::Failed(e)) => ("failed", None, Some(llm_error_code(e))),
        Ok(SummaryOutcome::Cancelled) => ("cancelled", None, None),
        Err(_) => ("failed", None, None),
    };
    SummaryEvent {
        source,
        outcome,
        draft_id,
        error,
    }
}

/// Starts Stop & Summarize on its own task and returns at once with the
/// phase `summarizing`; the task emits `Summary{source:"stop"}` and
/// refreshes the status. `invalid_transition` unless recording or paused
/// (a second click while a Stop runs included).
pub async fn stop_and_summarize(core: &Arc<AppCore>) -> Result<SessionView, CommandError> {
    refuse_while_quitting(core)?;
    let invalid = || CommandError::new("invalid_transition");
    let current = core.refresh_status().await;
    if !matches!(core.cached_phase(), Phase::Recording | Phase::Paused) {
        tracing::warn!(phase = current.phase, code = "stop_refused", "stop refused");
        return Err(invalid());
    }
    let Some((id, cancel)) = core.begin_stop() else {
        return Err(invalid());
    };
    let day = core.zone.today(core.clock.now_ms());
    // The slot is taken, so the cache reads `summarizing` from here on,
    // before the task can run (or finish).
    let view = core.refresh_status().await;
    let task_core = core.clone();
    tokio::spawn(async move {
        let core = task_core;
        let deps = core.pass2_deps(day, cancel).await;
        let outcome = core.session.stop_and_summarize(deps).await;
        core.end_stop(id);
        if let Err(e) = &outcome {
            core.session_error("stop", e).await;
        }
        crate::notices::map::on_stop_outcome(&core, &outcome).await;
        let event = summary_event("stop", &outcome);
        tracing::info!(outcome = event.outcome, error = ?event.error, "stop finished");
        core.ui.emit(UiEvent::Summary(event));
        crate::pumps::cap_check(&core).await;
        core.refresh_status().await;
    });
    Ok(view)
}

/// Cancels the running Stop (nothing to do when none runs).
pub async fn cancel_summary(core: &AppCore) -> Result<(), CommandError> {
    if core.cancel_stop() {
        tracing::info!("stop cancelled by the user");
    }
    Ok(())
}

/// Today's LLM spend (`reports::cost::total` over the local day).
pub async fn get_header(core: &AppCore) -> Result<HeaderInfo, CommandError> {
    let today = core.zone.today(core.clock.now_ms());
    let total = core
        .session
        .with_store(|s| cost::total(s, today.start_ms, today.end_ms))
        .await?;
    Ok(HeaderInfo {
        cost_today_usd: total.usd,
        tokens_today: total.tokens,
        unknown_cost_calls: total.unknown_cost_calls,
        today: today.day.format("%Y-%m-%d").to_string(),
    })
}

pub async fn get_pairing_state(core: &AppCore) -> Result<PairingState, CommandError> {
    core.emit_pairing().await
}

/// "Stop and quit" (the no-tray modal): shuts the session down, then exits
/// 0 (`window::quit`).
pub async fn quit_app(core: &Arc<AppCore>, win: &dyn WindowControl) -> Result<(), CommandError> {
    crate::window::quit(core, win).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use worklens_platform::null::NullPlatform;

    use super::*;
    use crate::notices::{Condition, NoticePayload};
    use crate::testing::{NeverLlm, Rig, T0, TestCore, eventually, settle};

    #[tokio::test]
    async fn null_platform_is_degraded_and_start_is_refused() {
        let mut rig = Rig::new();
        rig.parts.platform = Arc::new(NullPlatform);
        let t = rig.build();
        assert!(t.core.cached_status().degraded);
        assert_eq!(
            t.core.notices.payload(Condition::Extension),
            Some(NoticePayload::extension("unsupported"))
        );
        let err = start_session(&t.core).await.expect_err("refused");
        assert_eq!(err.code, "degraded");
        assert_eq!(get_status(&t.core).await.expect("status").phase, "idle");
        assert_eq!(t.host.resyncs(), 0);
    }

    #[tokio::test]
    async fn a_new_session_disarms_a_batch_fallback() {
        let t = TestCore::build();
        t.core.sender.use_fallback_for(7);
        start_session(&t.core).await.expect("start");
        assert!(!t.core.sender.fallback_armed());
    }

    #[tokio::test]
    async fn start_and_resume_request_resync() {
        let t = TestCore::build();
        tokio::spawn(crate::pumps::watch_phase(t.core.clone()));
        let view = start_session(&t.core).await.expect("start");
        assert_eq!(view.phase, "recording");
        assert_eq!(view.started_at_ms, Some(T0));
        assert_eq!(t.host.resyncs(), 1);
        settle().await;
        assert_eq!(t.host.resyncs(), 1, "start resyncs once");
        let view = pause_session(&t.core, None).await.expect("pause");
        assert_eq!(view.phase, "paused");
        settle().await;
        assert_eq!(t.host.resyncs(), 1, "pause does not resync");
        let view = resume_session(&t.core).await.expect("resume");
        assert_eq!(view.phase, "recording");
        assert_eq!(
            t.core.cached_status().phase,
            "recording",
            "the cache is current"
        );
        assert!(eventually(|| t.host.resyncs() == 2).await, "resume resyncs");
        settle().await;
        assert_eq!(t.host.resyncs(), 2, "a manual resume resyncs exactly once");
    }

    #[tokio::test]
    async fn stop_runs_on_its_own_task_and_reports_nothing_recorded() {
        let t = TestCore::build();
        start_session(&t.core).await.expect("start");
        let view = stop_and_summarize(&t.core).await.expect("stop");
        assert_eq!(view.phase, "summarizing");
        assert_eq!(
            t.core.cached_phase(),
            worklens_core::session::Phase::Summarizing
        );
        assert!(
            t.sink.summaries().is_empty(),
            "the command returns before the Stop has run"
        );
        assert!(eventually(|| !t.sink.summaries().is_empty()).await);
        assert_eq!(
            t.sink.summaries(),
            vec![crate::ui::SummaryEvent {
                source: "stop",
                outcome: "nothing",
                draft_id: None,
                error: None,
            }]
        );
        assert!(eventually(|| t.core.cached_status().phase == "idle").await);
        assert_eq!(t.sink.sessions().last().expect("emitted").phase, "idle");
    }

    #[tokio::test]
    async fn double_stop_is_invalid_transition() {
        let t = TestCore::build();
        let idle = stop_and_summarize(&t.core).await.expect_err("idle");
        assert_eq!(idle.code, "invalid_transition");
        start_session(&t.core).await.expect("start");
        stop_and_summarize(&t.core).await.expect("first stop");
        let second = stop_and_summarize(&t.core).await.expect_err("second stop");
        assert_eq!(second.code, "invalid_transition");
        assert!(eventually(|| t.sink.summaries().len() == 1).await);
        settle().await;
        assert_eq!(t.sink.summaries().len(), 1, "one Stop ran");
    }

    #[tokio::test]
    async fn cancel_summary_cancels_the_running_stop() {
        let t = TestCore::build();
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        start_session(&t.core).await.expect("start");
        let today = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &today, T0)
            .await
            .expect("manual task");
        stop_and_summarize(&t.core).await.expect("stop");
        assert!(
            eventually(|| never.requests() == 1).await,
            "pass 2 is waiting on the model"
        );
        assert!(t.sink.summaries().is_empty());
        cancel_summary(&t.core).await.expect("cancel");
        assert!(eventually(|| !t.sink.summaries().is_empty()).await);
        let summary = t.sink.summaries().remove(0);
        assert_eq!((summary.source, summary.outcome), ("stop", "cancelled"));
        assert!(eventually(|| t.core.cached_status().phase == "idle").await);
    }

    #[tokio::test]
    async fn quit_app_exits_zero_after_shutdown() {
        let t = TestCore::build();
        start_session(&t.core).await.expect("start");
        let w = crate::testing::FakeWindow::watching(&t.core);
        quit_app(&t.core, w.as_ref()).await.expect("quit");
        assert_eq!(w.exits(), vec![(0, true)]);
        assert_eq!(get_status(&t.core).await.expect("status").phase, "idle");
    }

    #[tokio::test]
    async fn session_commands_are_refused_once_quitting() {
        // Start, once the exit has begun.
        let t = TestCore::build();
        assert!(t.core.shutdown_once().await);
        let err = start_session(&t.core).await.expect_err("start refused");
        assert_eq!(err.code, "invalid_transition");
        assert_eq!(t.core.session.status().await.phase, Phase::Idle);
        assert_eq!(t.host.resyncs(), 0);

        // Pause, Resume and Stop of a session that was running.
        let t = TestCore::build();
        start_session(&t.core).await.expect("start");
        pause_session(&t.core, None).await.expect("pause");
        // The exit has begun but its shutdown has not reached the session.
        t.core.mark_quitting();
        for err in [
            resume_session(&t.core).await.expect_err("resume"),
            pause_session(&t.core, None).await.expect_err("pause"),
            stop_and_summarize(&t.core).await.expect_err("stop"),
        ] {
            assert_eq!(err.code, "invalid_transition");
        }
        assert!(t.sink.summaries().is_empty(), "no Stop began");
        assert_eq!(t.core.session.status().await.phase, Phase::Paused);
    }

    #[tokio::test]
    async fn get_header_totals_today() {
        let t = TestCore::build();
        let header = get_header(&t.core).await.expect("header");
        assert_eq!(header.today, "2027-01-15");
        assert_eq!(header.tokens_today, 0);
        assert_eq!(header.unknown_cost_calls, 0);
        assert!(header.cost_today_usd.abs() < f64::EPSILON);
    }
}
