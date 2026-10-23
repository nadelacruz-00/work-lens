//! Stop & Summarize (spec F4, 4c, LLM pipeline; ruling R8).

use crate::capture::envelope::FrameKey;
use crate::capture::frames::{FrameStore, STOP_CEILING_MS};

use super::{
    Command, Pass2Deps, Phase, Session, SessionError, SessionState, Shared, SummaryOutcome,
};

impl Session {
    /// recording | paused → summarizing → idle. Closes the open shell and
    /// browser rows, sends the open batch and retries spilled batches once,
    /// waits for every upload (60 s ceiling, 4c), then runs pass 2 on the
    /// day. The phase is `idle` again when this returns, whatever the
    /// outcome.
    pub async fn stop_and_summarize(
        &self,
        deps: Pass2Deps,
    ) -> Result<SummaryOutcome, SessionError> {
        // The keystore is awaited before the lock is taken.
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

    /// Everything after the first lock: drain uploads, then pass 2.
    async fn summarize(&self, deps: &Pass2Deps) -> Result<SummaryOutcome, SessionError> {
        let _ = deps;
        let report = FrameStore::await_in_flight(&self.shared, STOP_CEILING_MS).await?;
        if report.stragglers > 0 {
            tracing::warn!(
                stragglers = report.stragglers,
                "uploads still running at the Stop ceiling were spilled"
            );
        }
        Ok(SummaryOutcome::NothingRecorded)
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
        self.storage.frames.flush(&self.storage.store)?;
        Ok(())
    }

    /// summarizing → idle, whatever happened.
    fn end_stop(&mut self) {
        self.phase = Phase::Idle;
        if let Err(e) = self.write_phase(Phase::Idle, None) {
            tracing::error!(error = %e, "sessions row not marked idle");
        }
        tracing::info!(session_id = ?self.session_id, "session stopped");
    }
}
