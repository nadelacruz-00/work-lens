//! Routing of focus, browser, session-signal and helper inputs through the
//! gate, the event log, the capture policy and the frame store (gate.rs
//! "Driving the gate"; obligations for Task 6). Every function here runs
//! under the session mutex.

use crate::capture::CaptureError;
use crate::capture::policy::{Frame, FrameSink};
use crate::events::browser::{BrowserEvent, BrowserOutcome};
use crate::events::gate::GateDecision;
use crate::events::{FocusOutcome, SessionOutcome, SessionSignal, ShellFocus};
use crate::time::Millis;

use super::{AwayReason, Phase, SessionError, SessionState, Shared, Storage};

impl SessionState {
    /// A shell focus: remembered always, routed only while recording.
    pub(super) fn route_focus(
        &mut self,
        shared: &Shared,
        focus: ShellFocus,
    ) -> Result<(), SessionError> {
        self.last_focus = Some(focus.clone());
        if self.phase != Phase::Recording {
            return Ok(());
        }
        self.decide_and_write(shared, focus)
    }

    /// Step 1 of the gate protocol: decide, then act on the answer. A new
    /// focus replaces a pending one (its wait timer is cancelled).
    pub(super) fn decide_and_write(
        &mut self,
        shared: &Shared,
        focus: ShellFocus,
    ) -> Result<(), SessionError> {
        self.cancel_pending();
        let decision = self.gate.decide(&focus, self.helper_connected);
        match decision {
            GateDecision::Wait { .. } => Ok(()),
            _ => self.write_focus(shared, &focus, decision),
        }
    }

    /// Writes the row a settled decision calls for and hands the decision to
    /// the capture policy: Allow → row + `on_row_written` + settle capture;
    /// Deny → hidden row, no capture; NoFocus → the open row is closed.
    fn write_focus(
        &mut self,
        shared: &Shared,
        focus: &ShellFocus,
        decision: GateDecision,
    ) -> Result<(), SessionError> {
        let Some(row) = decision.shell_row(focus) else {
            return Ok(());
        };
        let outcome = self.log.on_shell_focus(&self.storage.store, &row)?;
        let (written, closed) = match outcome {
            FocusOutcome::Opened { event_id, closed } => (Some(event_id), closed),
            FocusOutcome::Extended { event_id } => (Some(event_id), None),
            FocusOutcome::NoFocus { closed } => (None, closed),
            FocusOutcome::Ignored => (None, None),
        };
        if let Some(closed) = closed {
            self.policy.on_event_closed(closed);
        }
        self.current_row = written;
        if let Some(event_id) = written {
            self.gate.on_row_written(event_id);
            self.policy.on_focus(shared, event_id, decision);
        }
        Ok(())
    }

    /// Cancels the pending (waiting) focus and its timer.
    pub(super) fn cancel_pending(&mut self) {
        if let Some(timer) = self.pending.take().and_then(|p| p.timer) {
            timer.abort();
        }
    }

    pub(super) fn route_browser(
        &mut self,
        shared: &Shared,
        event: &BrowserEvent,
    ) -> Result<Option<BrowserOutcome>, SessionError> {
        let _ = (shared, event);
        Ok(None)
    }

    /// Lock, idle and sleep (and their ends) while recording or paused: the
    /// event log opens or closes the AFK gap; the reason is kept in memory
    /// and the phase never changes (spec 1255, R4).
    pub(super) fn route_signal(
        &mut self,
        signal: SessionSignal,
        ts_ms: Millis,
    ) -> Result<(), SessionError> {
        if !matches!(self.phase, Phase::Recording | Phase::Paused) {
            return Ok(());
        }
        let cause = match signal {
            SessionSignal::Locked => Some(AwayReason::Locked),
            SessionSignal::Sleep => Some(AwayReason::Sleep),
            SessionSignal::Idle => Some(AwayReason::Idle),
            SessionSignal::Unlocked | SessionSignal::Active | SessionSignal::Wake => None,
        };
        match self.log.on_session(&self.storage.store, signal, ts_ms)? {
            SessionOutcome::GapOpened { closed, .. } => {
                self.cancel_pending();
                if let Some(closed) = closed {
                    self.policy.on_event_closed(closed);
                }
                self.current_row = None;
                self.away = cause;
                tracing::info!(reason = ?cause.map(AwayReason::as_str), "away: recording paused automatically");
            }
            SessionOutcome::GapUpgraded { .. } => {
                self.away = cause;
                tracing::info!(reason = ?cause.map(AwayReason::as_str), "away reason raised");
            }
            SessionOutcome::GapClosed { .. } => {
                self.away = None;
                tracing::info!("back: automatic pause over");
            }
            SessionOutcome::StillAway | SessionOutcome::Unchanged => {}
        }
        Ok(())
    }

    pub(super) fn set_helper_connected(
        &mut self,
        shared: &Shared,
        connected: bool,
    ) -> Result<(), SessionError> {
        let _ = (shared, connected);
        Ok(())
    }

    pub(super) fn hide_app(
        &mut self,
        shared: &Shared,
        app_id: &str,
    ) -> Result<usize, SessionError> {
        let _ = (shared, app_id);
        Ok(0)
    }
}

impl FrameSink for Storage {
    fn accept(&mut self, frame: Frame) {
        if let Err(e) = self.frames.accept(&self.store, frame) {
            tracing::error!(error = %e, "frame not stored");
        }
    }

    fn capture_error(&mut self, event_id: i64, error: &CaptureError) {
        self.frames.capture_error(event_id, error);
    }
}
