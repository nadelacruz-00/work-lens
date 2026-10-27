//! Routing of focus, browser, session-signal and helper inputs through the
//! gate, the event log, the capture policy and the frame store (gate.rs
//! "Driving the gate"; obligations for Task 6). Every function here runs
//! under the session mutex.

use crate::capture::CaptureError;
use crate::capture::frames::FrameNotice;
use crate::capture::policy::{Frame, FrameSink};
use crate::events::browser::{BrowserEvent, BrowserKind, BrowserOutcome};
use crate::events::gate::GateDecision;
use crate::events::{FocusOutcome, HiddenReason, SessionOutcome, SessionSignal, ShellFocus};
use crate::rules::browser_title::browser_family;
use crate::telemetry::counters;
use crate::time::{DayRange, Millis};

use super::{
    AwayReason, Pending, Phase, SessionError, SessionState, Shared, Storage, nothing_focused,
};

impl SessionState {
    /// A shell focus: remembered always, routed only while recording.
    pub(super) fn route_focus(
        &mut self,
        shared: &Shared,
        focus: ShellFocus,
    ) -> Result<(), SessionError> {
        let focus = self.mark_hidden_app(focus);
        self.last_focus = Some(focus.clone());
        if self.phase != Phase::Recording {
            return Ok(());
        }
        self.decide_and_write(shared, focus)
    }

    /// Step 1 of the gate protocol: decide, then act on the answer. A new
    /// focus replaces a pending one (its wait timer is cancelled). Every
    /// path (live focus, replay on start/resume, wait timer) is marked for
    /// apps hidden after the fact here.
    pub(super) fn decide_and_write(
        &mut self,
        shared: &Shared,
        focus: ShellFocus,
    ) -> Result<(), SessionError> {
        let focus = self.mark_hidden_app(focus);
        self.cancel_pending();
        let decision = self.gate.decide(&focus, self.helper_connected);
        self.hide_revoked()?;
        match decision {
            GateDecision::Wait { until_ms } => {
                // Nothing is written yet; the previous event's capture stops
                // now (its row stays open until this focus is decided).
                self.policy.on_gate_change(decision);
                self.current_row = None;
                self.arm_wait(shared, focus, until_ms);
                Ok(())
            }
            _ => self.write_focus(shared, &focus, decision),
        }
    }

    /// Step 4: one timer per pending focus, at `until_ms`.
    fn arm_wait(&mut self, shared: &Shared, focus: ShellFocus, until_ms: Millis) {
        let token = self.new_token();
        let delay = u64::try_from(until_ms.saturating_sub(self.now())).unwrap_or(0);
        let timer = self.spawn_timer(shared, delay, "gate wait", move |st, shared| {
            st.on_wait_elapsed(shared, token)
        });
        self.pending = Some(Pending {
            focus,
            token,
            timer,
        });
    }

    /// The wait timer `token` fired: decide again (never Wait at or after
    /// `until_ms`) and act on the answer.
    fn on_wait_elapsed(&mut self, shared: &Shared, token: u64) -> Result<(), SessionError> {
        if self.pending.as_ref().map(|p| p.token) != Some(token) {
            return Ok(());
        }
        let Some(pending) = self.pending.take() else {
            return Ok(());
        };
        self.decide_and_write(shared, pending.focus)
    }

    /// Step 6: hide every earlier row the gate revoked.
    fn hide_revoked(&mut self) -> Result<(), SessionError> {
        for r in self.gate.take_revoked() {
            self.hide_rows(&[r.event_id], r.reason)?;
        }
        Ok(())
    }

    /// Hides rows after the fact: capture of each stops first (an in-flight
    /// tick then drops its frame), then the row loses title, URL and app,
    /// then its frames are discarded (R20) so none reaches the LLM.
    fn hide_rows(&mut self, ids: &[i64], reason: HiddenReason) -> Result<usize, SessionError> {
        let mut hidden = 0;
        for &id in ids {
            self.policy.on_event_closed(id);
            if self.log.hide_shell_row(&self.storage.store, id, reason)? {
                hidden += 1;
            }
        }
        self.storage
            .frames
            .discard_event_frames(&self.storage.store, ids)?;
        Ok(hidden)
    }

    /// A changed decision for the current focus (browser event, helper
    /// disconnect), acted on as in step 1 (gate.rs steps 3 and 5).
    fn apply_gate_change(
        &mut self,
        shared: &Shared,
        decision: GateDecision,
    ) -> Result<(), SessionError> {
        if let Some(pending) = self.pending.take() {
            // A pending wait resolved (Allow) or denied (helper offline):
            // write its row now, dated at the focus.
            if let Some(timer) = pending.timer {
                timer.abort();
            }
            return self.write_focus(shared, &pending.focus, decision);
        }
        // A revoked Allow cancels the settle; `Allow { periodic_allowed:
        // false }` is re-checked by the next periodic tick.
        self.policy.on_gate_change(decision);
        if let (GateDecision::Deny { reason }, Some(row)) = (decision, self.current_row) {
            self.hide_rows(&[row], reason)?;
        }
        Ok(())
    }

    /// A focus of an app hidden after the fact is hidden itself.
    fn mark_hidden_app(&self, focus: ShellFocus) -> ShellFocus {
        let hidden = focus
            .wm_class
            .as_deref()
            .map(str::trim)
            .is_some_and(|c| self.hidden_apps.contains(c));
        if hidden && !focus.hidden {
            ShellFocus {
                hidden: true,
                hidden_reason: Some(HiddenReason::HiddenApp),
                ..focus
            }
        } else {
            focus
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
        // While not recording nothing is stored and only an unpaired
        // profile's pairing request is reported. A blur is still written to
        // the log (it ends the profile's row, M1) and reaches the gate,
        // since it can revoke a row written before the pause or Stop.
        if self.phase != Phase::Recording && event.token_ok {
            if event.kind == BrowserKind::Blur {
                self.log.on_browser(&self.storage.store, event)?;
                let change = self.gate.on_browser_event(event);
                self.hide_revoked()?;
                if let Some(decision) = change {
                    self.apply_gate_change(shared, decision)?;
                }
            }
            return Ok(None);
        }
        let outcome = self.log.on_browser(&self.storage.store, event)?;
        if outcome.for_gate() {
            let change = self.gate.on_browser_event(event);
            self.hide_revoked()?;
            if let Some(decision) = change {
                self.apply_gate_change(shared, decision)?;
            }
        }
        Ok(Some(outcome))
    }

    /// Lock, idle and sleep (and their ends) while recording or paused: the
    /// event log opens or closes the AFK gap; the reason is kept in memory
    /// and the phase never changes (spec 1255, R4).
    pub(super) fn route_signal(
        &mut self,
        shared: &Shared,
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
                // Work time ends here for the browser rows too (M1).
                self.log.close_open_browser(&self.storage.store, ts_ms)?;
                // Nothing is focused for the gate either: an uncaptured
                // event-allowed row moves into its revocable "previous" set,
                // so a blur arriving during the gap still hides it.
                self.gate
                    .decide(&nothing_focused(ts_ms), self.helper_connected);
                self.hide_revoked()?;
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
        // Back from a suspend or the lock screen: a timed pause that ended
        // meanwhile is over now, not when its (monotonic) timer fires.
        if matches!(signal, SessionSignal::Wake | SessionSignal::Unlocked) {
            self.resume_if_due(shared);
        }
        Ok(())
    }

    pub(super) fn set_helper_connected(
        &mut self,
        shared: &Shared,
        connected: bool,
    ) -> Result<(), SessionError> {
        let was = std::mem::replace(&mut self.helper_connected, connected);
        if !was && connected {
            counters().helper_connects.inc();
        }
        // A browser window denied only because no host was connected is
        // checked again, dated now: the host that just connected sends the
        // extension a resync, whose fresh answer arrives within the wait.
        if !was
            && connected
            && self.phase == Phase::Recording
            && self.gate.current()
                == Some(GateDecision::Deny {
                    reason: HiddenReason::HelperOffline,
                })
        {
            tracing::info!("browser helper connected: checking the focused browser window again");
            self.end_focus(shared)?;
            self.replay_focus(shared)?;
        }
        if was && !connected {
            tracing::info!("browser helper disconnected");
            let change = self.gate.on_helper_disconnected();
            self.hide_revoked()?;
            if let Some(decision) = change {
                self.apply_gate_change(shared, decision)?;
            }
        }
        Ok(())
    }

    /// R20: hides `app_id`'s rows of the local `day` (any session that day,
    /// M4) and of the current (or last) recording, open or closed, discards
    /// their frames and hides its later focuses. A pending focus of the app
    /// is routed again, now hidden. For a browser app (one with a
    /// `browser_family`) the same span's browser rows of that family are
    /// hidden too and the family's extension events are dropped until
    /// [`Self::unhide_app`] (decision on the S4 Task 6 question), so a
    /// hidden browser's tab titles never reach pass 2.
    ///
    /// Capture of each hidden shell row stops before its frames are
    /// discarded (`hide_rows`: `on_event_closed` first), so a capture tick
    /// in flight cannot add a frame afterwards.
    ///
    /// Forward-only for what is already summarised (ruling M4): pass-1
    /// tasks made from frames uploaded before the hide are not rewritten, so
    /// they can still name the app in pass 2. S6's picker copy must say so
    /// (hiding removes the app's window titles from today and stops its
    /// capture from now on; summaries already made stay).
    pub(super) fn hide_app(
        &mut self,
        shared: &Shared,
        app_id: &str,
        day: &DayRange,
    ) -> Result<usize, SessionError> {
        let app_id = app_id.trim();
        if app_id.is_empty() {
            return Ok(0);
        }
        self.hidden_apps.insert(app_id.to_owned());
        // A later replay (start, resume) must not resurrect it.
        if let Some(last) = self.last_focus.take() {
            self.last_focus = Some(self.mark_hidden_app(last));
        }
        let shell_ids = self.rows_to_hide(day, |source, app, _| {
            source == "shell" && app.map(str::trim) == Some(app_id)
        })?;
        let mut hidden = self.hide_rows(&shell_ids, HiddenReason::HiddenApp)?;
        // A browser: its family's browser rows of the same span lose their
        // tab titles and URLs too (an open one ends now), and its later
        // events are dropped while it is hidden (`family_hidden`).
        if let Some(family) = browser_family(app_id) {
            // A family event buffered before the hide authorises nothing.
            self.gate.forget_family(family);
            let browser_ids = self.rows_to_hide(day, |source, _, browser| {
                source == "browser" && browser.and_then(browser_family) == Some(family)
            })?;
            let now = self.now();
            hidden += self.log.hide_browser_rows(
                &self.storage.store,
                &browser_ids,
                HiddenReason::HiddenApp,
                now,
            )?;
        }
        let pending_is_app = self
            .pending
            .as_ref()
            .is_some_and(|p| p.focus.wm_class.as_deref().map(str::trim) == Some(app_id));
        if pending_is_app && let Some(pending) = self.pending.take() {
            if let Some(timer) = pending.timer {
                timer.abort();
            }
            let focus = self.mark_hidden_app(pending.focus);
            self.decide_and_write(shared, focus)?;
        }
        tracing::info!(rows = hidden, "app hidden after the fact");
        Ok(hidden)
    }
}

impl SessionState {
    /// The visible work rows a retroactive hide covers, by id: open ones,
    /// those overlapping the local `day` (any session that day, M4) and
    /// those of the current (or last) recording, which may have begun before
    /// the day did, that `keep(source, app_id, browser)` selects.
    fn rows_to_hide(
        &self,
        day: &DayRange,
        keep: impl Fn(&str, Option<&str>, Option<&str>) -> bool,
    ) -> Result<Vec<i64>, SessionError> {
        let since: Option<Millis> = match self.session_id {
            Some(id) => Some(self.storage.store.conn().query_row(
                "SELECT started_at FROM sessions WHERE id = ?1",
                [id],
                |r| r.get(0),
            )?),
            None => None,
        };
        let mut stmt = self.storage.store.conn().prepare(
            "SELECT id, source, app_id, browser FROM events
             WHERE source IN ('shell', 'browser') AND afk = 0 AND hidden = 0
               AND (ended_at IS NULL
                    OR (started_at < ?2 AND ended_at > ?1)
                    OR started_at >= ?3)
             ORDER BY id",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![day.start_ms, day.end_ms, since.unwrap_or(Millis::MAX)],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )?;
        let mut ids = Vec::new();
        for row in rows {
            let (id, source, app, browser) = row?;
            if keep(&source, app.as_deref(), browser.as_deref()) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// Whether `event` comes from a browser family one of whose apps is
    /// hidden: such events are dropped (nothing stored, nothing gated).
    pub(super) fn family_hidden(&self, event: &BrowserEvent) -> bool {
        let Some(family) = event.browser.as_deref().and_then(browser_family) else {
            return false;
        };
        self.hidden_apps
            .iter()
            .any(|app| browser_family(app) == Some(family))
    }

    /// Replaces the after-the-fact hidden list with `apps` (the extension's
    /// persistent list, read after each pairing and each Privacy read).
    /// Rewrites no rows and leaves a remembered or pending focus as it is:
    /// the next focus is marked by the new list. A browser family the list
    /// newly hides forgets its buffered extension events, as
    /// [`Self::hide_app`] does, so they authorise nothing.
    pub(super) fn set_hidden_apps(&mut self, apps: Vec<String>) {
        let apps: std::collections::BTreeSet<String> = apps
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .map(str::to_owned)
            .collect();
        for app in apps.difference(&self.hidden_apps) {
            if let Some(family) = browser_family(app) {
                self.gate.forget_family(family);
            }
        }
        self.hidden_apps = apps;
        tracing::info!(apps = self.hidden_apps.len(), "hidden apps replaced");
    }

    /// Takes `app_id` off the after-the-fact hidden list; a remembered or
    /// pending focus of it is no longer hidden, and while recording the
    /// current focus of it is routed again (recorded and captured anew).
    pub(super) fn unhide_app(&mut self, shared: &Shared, app_id: &str) -> Result<(), SessionError> {
        let app_id = app_id.trim();
        if !self.hidden_apps.remove(app_id) {
            return Ok(());
        }
        let is_app = |f: &ShellFocus| f.wm_class.as_deref().map(str::trim) == Some(app_id);
        // Only our own marking is undone: a focus the shell sent hidden has
        // no class and stays hidden.
        let unmark = |f: ShellFocus| {
            if is_app(&f) && f.hidden && f.hidden_reason == Some(HiddenReason::HiddenApp) {
                ShellFocus {
                    hidden: false,
                    hidden_reason: None,
                    ..f
                }
            } else {
                f
            }
        };
        let current = self.last_focus.as_ref().is_some_and(is_app);
        if let Some(last) = self.last_focus.take() {
            self.last_focus = Some(unmark(last));
        }
        if let Some(pending) = self.pending.as_mut() {
            pending.focus = unmark(pending.focus.clone());
        }
        tracing::info!("app no longer hidden");
        if current && self.phase == Phase::Recording {
            self.replay_focus(shared)?;
        }
        Ok(())
    }
}

impl FrameSink for Storage {
    /// A kept frame ends a capturer failure streak; a store error raises
    /// [`FrameNotice::FrameNotStored`] once per streak of such errors.
    fn accept(&mut self, frame: Frame) {
        self.capture_failing = false;
        let event_id = frame.event_id;
        match self.frames.accept(&self.store, frame) {
            Ok(()) => self.store_failing = false,
            Err(e) => {
                tracing::error!(event_id, error = %e, code = "frame_not_stored", "frame not stored");
                if !self.store_failing {
                    self.store_failing = true;
                    self.notices.push(FrameNotice::FrameNotStored {
                        event_id,
                        reason: e.to_string(),
                    });
                }
                self.frames.note_disk_full(&e);
            }
        }
    }

    /// One notice per capturer failure streak: the policy reports every
    /// failed tick, the user sees the first.
    fn capture_error(&mut self, event_id: i64, error: &CaptureError) {
        if matches!(error, CaptureError::Capture(_)) {
            if self.capture_failing {
                tracing::debug!(event_id, "capture still failing; notice not repeated");
                return;
            }
            self.capture_failing = true;
        }
        self.frames.capture_error(event_id, error);
    }
}
