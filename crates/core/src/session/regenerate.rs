//! Regenerate (Report Studio): pass 2 again on a stopped day.

use super::{Command, Pass2Deps, Session, SessionError, SummaryOutcome};

impl Session {
    /// Runs pass 2 again on `deps.day`, idle only (any other phase is
    /// [`SessionError::InvalidTransition`] with [`Command::Regenerate`]);
    /// the phase does not change. Same path as Stop's last step: the input
    /// uses [`Pass2Deps::yesterday_override`] when set (else the finalized
    /// reference) and the Merge Day [`Pass2Deps::sessions`]; pass 2 runs
    /// without the lock. On success a new draft row is inserted (its
    /// `yesterday_ref` is the text sent) and the calls are recorded with
    /// its id; the earlier rows stay. Nothing recorded writes nothing; a
    /// failure records the attempts and keeps every row.
    ///
    /// [`Pass2Deps::cancel`] ends it at any await with
    /// [`SummaryOutcome::Cancelled`] and no draft row (S6 cancels the
    /// running one when the user clicks Regenerate again). When the
    /// session is no longer idle with the same last recording by the time
    /// pass 2 returns (Start, or a whole recording and its Stop, happened
    /// meanwhile) the result is stale: no draft row, also
    /// [`SummaryOutcome::Cancelled`]. Either way the pass-2 attempts that
    /// reached the model are recorded with no draft id. Core does not
    /// serialise concurrent regenerates beyond this.
    pub async fn regenerate(&self, deps: Pass2Deps) -> Result<SummaryOutcome, SessionError> {
        tracing::info!(day = %deps.day.day, "regenerate requested");
        self.draft_day(&deps, Some(Command::Regenerate)).await
    }
}
