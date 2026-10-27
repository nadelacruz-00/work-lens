//! Stop & Summarize (spec F4, 4c, LLM pipeline; ruling R8).

use tokio::sync::watch;

use crate::capture::envelope::FrameKey;
use crate::capture::frames::{FrameStore, RetryScope, STOP_CEILING_MS};
use crate::eod::drafts::{StoredDraft, insert_draft, resolve_yesterday_ref};
use crate::eod::pass2::{build_input_for, run_pass2_into};
use crate::llm::record_calls;

use super::{
    CancelToken, Command, Pass2Deps, Phase, Session, SessionError, SessionState, Shared,
    SummaryOutcome,
};

/// A Stop in progress, as `shutdown` sees it: its cancel token and a flag
/// that turns true once the session is idle again.
#[derive(Clone)]
pub(super) struct Stopping {
    cancel: CancelToken,
    done: watch::Receiver<bool>,
}

impl Stopping {
    /// Cancels the Stop and waits until it has ended.
    pub(super) async fn cancel_and_wait(mut self) {
        self.cancel.cancel();
        // An error means the Stop ended without saying so (no runtime to
        // finish it on): nothing more to wait for.
        let _ = self.done.wait_for(|done| *done).await;
    }
}

/// Ends a Stop however its future ends. [`StopGuard::finish`] is the
/// normal end; if the future is dropped first (aborted, or cancelled by
/// dropping it), `Drop` fails and spills the uploads still in flight and
/// returns the session to idle, under the lock if it is free, otherwise on
/// a task spawned on the runtime.
struct StopGuard {
    shared: Shared,
    done: Option<watch::Sender<bool>>,
}

impl StopGuard {
    fn finish(mut self, st: &mut SessionState) {
        st.end_stop();
        if let Some(done) = self.done.take() {
            done.send_replace(true);
        }
    }
}

impl Drop for StopGuard {
    fn drop(&mut self) {
        let Some(done) = self.done.take() else {
            return;
        };
        tracing::warn!(
            code = "stop_dropped",
            "Stop & Summarize dropped before it finished; ending it"
        );
        if let Ok(mut st) = self.shared.try_lock() {
            st.abandon_stop();
            done.send_replace(true);
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!(
                code = "stop_no_runtime",
                "no tokio runtime: the session stays summarizing"
            );
            return;
        };
        let shared = self.shared.clone();
        runtime.spawn(async move {
            shared.lock().await.abandon_stop();
            done.send_replace(true);
        });
    }
}

impl Session {
    /// recording | paused → summarizing → idle. Closes the open shell and
    /// browser rows, sends the open batch, waits for the uploads in flight,
    /// retries spilled batches once and waits for those (one 60 s ceiling,
    /// 4c), then runs pass 2 on the day. The phase is `idle` again when
    /// this returns, whatever the outcome.
    ///
    /// Cancel-safe. [`Pass2Deps::cancel`] stops it at any await: the
    /// uploads still running are failed and spilled, pass 2 is skipped (or
    /// its result dropped; the attempts that reached the model are still
    /// recorded, with no draft id), the draft is untouched and it returns
    /// [`SummaryOutcome::Cancelled`]. Dropping or aborting the future does
    /// the same, without a result and without recording pass-2 calls.
    pub async fn stop_and_summarize(
        &self,
        deps: Pass2Deps,
    ) -> Result<SummaryOutcome, SessionError> {
        // Rejected before the keystore is ever asked; the keystore is
        // awaited without the lock, then the command is checked again.
        self.shared.lock().await.check(Command::StopAndSummarize)?;
        let key = self.deps.keys.frame_key().await;
        let (done, done_rx) = watch::channel(false);
        {
            let mut st = self.shared.lock().await;
            st.check(Command::StopAndSummarize)?;
            if let Err(e) = st.begin_stop(&self.shared, key) {
                st.end_stop();
                return Err(e);
            }
            st.stopping = Some(Stopping {
                cancel: deps.cancel.clone(),
                done: done_rx,
            });
        }
        // From here on the session returns to idle however this future
        // ends.
        let guard = StopGuard {
            shared: self.shared.clone(),
            done: Some(done),
        };
        let result = self.summarize(&deps).await;
        let mut st = self.shared.lock().await;
        guard.finish(&mut st);
        result
    }

    /// Everything after the first lock: drain uploads (4c), then
    /// [`Self::draft_day`].
    async fn summarize(&self, deps: &Pass2Deps) -> Result<SummaryOutcome, SessionError> {
        // Spec F4: wait for the uploads in flight (the queue stays open),
        // retry the spills once (including any upload that just failed),
        // then close the queue and wait for the retries, all within one
        // 60 s ceiling (4c).
        let cancel = &deps.cancel;
        let clock = self.deps.clock.clone();
        let deadline = clock.now_ms().saturating_add(STOP_CEILING_MS as i64);
        let first =
            FrameStore::await_uploads_or(&self.shared, STOP_CEILING_MS, cancel.cancelled()).await?;
        if cancel.is_cancelled() {
            return Ok(cancelled(first.stragglers));
        }
        let remaining = u64::try_from(deadline.saturating_sub(clock.now_ms())).unwrap_or(0);
        if remaining > 0 {
            let mut st = self.shared.lock().await;
            let st = &mut *st;
            let retried = st
                .storage
                .frames
                .retry_spilled(&st.storage.store, RetryScope::Failed)?;
            if retried > 0 {
                tracing::info!(batches = retried, "spilled batches retried by Stop");
            }
        } else {
            tracing::warn!(
                code = "stop_ceiling",
                "Stop ceiling reached: spilled batches not retried"
            );
        }
        let second =
            FrameStore::await_in_flight_or(&self.shared, remaining, cancel.cancelled()).await?;
        let stragglers = first.stragglers + second.stragglers;
        if cancel.is_cancelled() {
            return Ok(cancelled(stragglers));
        }
        if stragglers > 0 {
            tracing::warn!(
                stragglers,
                code = "stop_stragglers",
                "uploads still running at the Stop ceiling were spilled"
            );
        }
        self.draft_day(deps, None).await
    }

    /// Pass 2 on `deps.day` and the draft it writes: Stop's last step and
    /// [`Session::regenerate`]. `check`, when given, is checked under the
    /// first lock, and the result is then only written while that check's
    /// world still holds: the session is in the same phase with the same
    /// last recording (a Regenerate overtaken by Start, or by a whole
    /// recording and its Stop, would otherwise insert a stale draft after
    /// Stop's and become the latest). The input is built under a short
    /// lock (Yesterday's Ref by [`resolve_yesterday_ref`], the Merge Day
    /// sessions), pass 2 runs without it, and the outcome is stored under a
    /// second lock (R8): a draft row with its calls, the calls alone when
    /// pass 2 failed, nothing when the day has nothing recorded.
    ///
    /// [`Pass2Deps::cancel`] ends it at any await with
    /// [`SummaryOutcome::Cancelled`] and no draft row; so does a stale
    /// result. Either way the attempts that reached the model are recorded
    /// with no draft id, so the spending cap never under-counts.
    pub(super) async fn draft_day(
        &self,
        deps: &Pass2Deps,
        check: Option<Command>,
    ) -> Result<SummaryOutcome, SessionError> {
        let cancel = &deps.cancel;
        let (input, yesterday, checked) = {
            let st = self.shared.lock().await;
            let checked = match check {
                Some(command) => {
                    st.check(command)?;
                    Some((st.phase, st.session_id))
                }
                None => None,
            };
            if cancel.is_cancelled() {
                return Ok(pass2_cancelled(deps));
            }
            let store = &st.storage.store;
            let yesterday =
                resolve_yesterday_ref(store, deps.day.day, deps.yesterday_override.as_deref())?
                    .map(|(text, _)| text);
            let input = build_input_for(
                store,
                &deps.day,
                deps.sessions.as_deref(),
                deps.never_include.clone(),
                yesterday.clone(),
            )?;
            (input, yesterday, checked)
        };
        // The records live here, not in the pass-2 future, so a cancel that
        // drops the future keeps the attempts already made.
        let mut calls = Vec::new();
        let started = std::time::Instant::now();
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            result = run_pass2_into(
                deps.client.as_ref(),
                self.deps.clock.as_ref(),
                self.deps.sleeper.as_ref(),
                &deps.retry,
                &input,
                &deps.model,
                &deps.fallback_models,
                &mut calls,
            ) => Some(result),
        };
        if let Some(r) = &result {
            crate::telemetry::log_elapsed_ok(crate::telemetry::SPAN_PASS2, started, r.is_ok());
        }
        let st = self.shared.lock().await;
        let store = &st.storage.store;
        let Some(result) = result.filter(|_| !cancel.is_cancelled()) else {
            record_calls(store, &calls)?;
            return Ok(pass2_cancelled(deps));
        };
        if let Some((phase, session_id)) = checked
            && (st.phase != phase || st.session_id != session_id)
        {
            record_calls(store, &calls)?;
            tracing::info!(
                day = %deps.day.day,
                phase = st.phase.as_str(),
                "pass 2 result stale (a recording started meanwhile); no draft written"
            );
            return Ok(SummaryOutcome::Cancelled);
        }
        match result {
            Ok(None) => {
                record_calls(store, &calls)?;
                tracing::info!(day = %deps.day.day, "nothing recorded today; pass 2 not called");
                Ok(SummaryOutcome::NothingRecorded)
            }
            Ok(Some((draft, completion))) => {
                let now = self.deps.clock.now_ms();
                let id = insert_draft(
                    store,
                    deps.day.day,
                    &draft,
                    Some(&completion.model),
                    yesterday.as_deref(),
                    now,
                )?;
                let calls: Vec<_> = calls.into_iter().map(|c| c.with_draft_id(id)).collect();
                record_calls(store, &calls)?;
                tracing::info!(day = %deps.day.day, draft_id = id, "end-of-day draft written");
                Ok(SummaryOutcome::Drafted(StoredDraft {
                    id,
                    day: deps.day.day,
                    created_at_ms: now,
                    draft,
                    model: Some(completion.model),
                    finalized_at_ms: None,
                    yesterday_ref: yesterday,
                }))
            }
            Err(error) => {
                // The previous draft (if any) stays; events and tasks are
                // untouched.
                record_calls(store, &calls)?;
                tracing::warn!(day = %deps.day.day, error = %error, code = "pass2_failed", "pass 2 failed; draft unchanged");
                Ok(SummaryOutcome::Failed(error))
            }
        }
    }
}

/// Pass 2 cancelled (its result, if any, dropped; the attempts made are
/// recorded by the caller), logged.
fn pass2_cancelled(deps: &Pass2Deps) -> SummaryOutcome {
    tracing::info!(day = %deps.day.day, "pass 2 cancelled; draft unchanged");
    SummaryOutcome::Cancelled
}

/// The cancelled outcome, logged.
fn cancelled(stragglers: usize) -> SummaryOutcome {
    tracing::info!(
        stragglers,
        "Stop & Summarize cancelled: uploads spilled, draft unchanged"
    );
    SummaryOutcome::Cancelled
}

impl SessionState {
    /// Stop, under the lock: summarizing; no timer, focus or capture left;
    /// open rows closed; the open batch sent.
    fn begin_stop(&mut self, shared: &Shared, key: Option<FrameKey>) -> Result<(), SessionError> {
        let now = self.now();
        if let Some(id) = self.session_id {
            self.storage.store.conn().execute(
                "UPDATE sessions SET state = 'summarizing', pause_reason = NULL, ended_at = ?2
                 WHERE id = ?1",
                rusqlite::params![id, now],
            )?;
        }
        self.set_phase(Phase::Summarizing);
        self.set_pause_timer(None);
        self.paused_until = None;
        self.end_focus(shared)?;
        self.log.close_open(&self.storage.store, now)?;
        self.away = None;
        // A key fetched now encrypts Stop's spills; a None (keystore
        // locked for a moment) keeps the key held since start.
        if key.is_some() {
            self.storage.frames.set_frame_key(key);
        }
        // The open batch is sent now; the spills are retried after the
        // in-flight wait (see `summarize`).
        self.storage.frames.flush(&self.storage.store)?;
        Ok(())
    }

    /// The Stop future was dropped: the uploads it was waiting for were
    /// aborted with it, so every upload still in flight is failed and
    /// spilled (no batch left `sending`), then summarizing → idle.
    fn abandon_stop(&mut self) {
        match self.storage.frames.fail_in_flight(&self.storage.store) {
            Ok(n) if n > 0 => tracing::warn!(
                batches = n,
                code = "stop_uploads_spilled",
                "uploads of a dropped Stop spilled"
            ),
            Ok(_) => {}
            Err(e) => {
                tracing::error!(error = %e, code = "stop_uploads_not_spilled", "uploads of a dropped Stop not spilled")
            }
        }
        self.end_stop();
    }

    /// summarizing → idle, whatever happened.
    fn end_stop(&mut self) {
        self.stopping = None;
        self.set_phase(Phase::Idle);
        // Spills stay retryable while idle (`Session::retry_spilled`).
        self.storage.frames.reopen_queue();
        self.log.set_session(None);
        if let Err(e) = self.write_phase(Phase::Idle, None) {
            tracing::error!(error = %e, code = "session_idle_not_marked", "sessions row not marked idle");
        }
        tracing::info!(session_id = ?self.session_id, "session stopped");
    }
}
