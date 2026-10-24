//! Stop & Summarize (spec F4, 4c, LLM pipeline; ruling R8).

use crate::capture::envelope::FrameKey;
use crate::capture::frames::{FrameStore, RetryScope, STOP_CEILING_MS};
use crate::eod::drafts::{StoredDraft, insert_draft, reference_text, yesterday_ref};
use crate::eod::pass2::{build_input, run_pass2};
use crate::llm::record_calls;

use super::{
    Command, Pass2Deps, Phase, Session, SessionError, SessionState, Shared, SummaryOutcome,
};

impl Session {
    /// recording | paused → summarizing → idle. Closes the open shell and
    /// browser rows, sends the open batch, waits for the uploads in flight,
    /// retries spilled batches once and waits for those (one 60 s ceiling,
    /// 4c), then runs pass 2 on the day. The phase is `idle` again when this returns, whatever the
    /// outcome.
    pub async fn stop_and_summarize(
        &self,
        deps: Pass2Deps,
    ) -> Result<SummaryOutcome, SessionError> {
        // Rejected before the keystore is ever asked; the keystore is
        // awaited without the lock, then the command is checked again.
        self.shared.lock().await.check(Command::StopAndSummarize)?;
        let key = self.deps.keys.frame_key().await;
        {
            let mut st = self.shared.lock().await;
            st.check(Command::StopAndSummarize)?;
            if let Err(e) = st.begin_stop(&self.shared, key) {
                st.end_stop();
                return Err(e);
            }
        }
        let result = self.summarize(&deps).await;
        self.shared.lock().await.end_stop();
        result
    }

    /// Everything after the first lock: drain uploads (4c), build the day
    /// and run pass 2 without the lock, then store the outcome (R8).
    async fn summarize(&self, deps: &Pass2Deps) -> Result<SummaryOutcome, SessionError> {
        // Spec F4: wait for the uploads in flight (the queue stays open),
        // retry the spills once (including any upload that just failed),
        // then close the queue and wait for the retries, all within one
        // 60 s ceiling (4c).
        let clock = self.deps.clock.clone();
        let deadline = clock.now_ms().saturating_add(STOP_CEILING_MS as i64);
        let first = FrameStore::await_uploads(&self.shared, STOP_CEILING_MS).await?;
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
            tracing::warn!("Stop ceiling reached: spilled batches not retried");
        }
        let second = FrameStore::await_in_flight(&self.shared, remaining).await?;
        let stragglers = first.stragglers + second.stragglers;
        if stragglers > 0 {
            tracing::warn!(
                stragglers,
                "uploads still running at the Stop ceiling were spilled"
            );
        }
        let (input, yesterday) = {
            let st = self.shared.lock().await;
            let store = &st.storage.store;
            let yesterday = yesterday_ref(store, deps.day.day)?.map(|d| reference_text(&d.draft));
            let input = build_input(
                store,
                &deps.day,
                deps.never_include.clone(),
                yesterday.clone(),
            )?;
            (input, yesterday)
        };
        let pass2 = run_pass2(
            deps.client.as_ref(),
            self.deps.clock.as_ref(),
            self.deps.sleeper.as_ref(),
            &deps.retry,
            &input,
            &deps.model,
            &deps.fallback_models,
        )
        .await;
        let st = self.shared.lock().await;
        let store = &st.storage.store;
        match pass2.result {
            Ok(None) => {
                record_calls(store, &pass2.calls)?;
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
                let calls: Vec<_> = pass2
                    .calls
                    .into_iter()
                    .map(|c| c.with_draft_id(id))
                    .collect();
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
                record_calls(store, &pass2.calls)?;
                tracing::warn!(day = %deps.day.day, error = %error, "pass 2 failed; draft unchanged");
                Ok(SummaryOutcome::Failed(error))
            }
        }
    }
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
        self.phase = Phase::Summarizing;
        self.set_pause_timer(None);
        self.paused_until = None;
        self.end_focus(shared)?;
        self.log.close_open(&self.storage.store, now)?;
        self.away = None;
        self.storage.frames.set_frame_key(key);
        // The open batch is sent now; the spills are retried after the
        // in-flight wait (see `summarize`).
        self.storage.frames.flush(&self.storage.store)?;
        Ok(())
    }

    /// summarizing → idle, whatever happened.
    fn end_stop(&mut self) {
        self.phase = Phase::Idle;
        self.log.set_session(None);
        if let Err(e) = self.write_phase(Phase::Idle, None) {
            tracing::error!(error = %e, "sessions row not marked idle");
        }
        tracing::info!(session_id = ?self.session_id, "session stopped");
    }
}
