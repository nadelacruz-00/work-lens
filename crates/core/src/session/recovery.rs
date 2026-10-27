//! Launch recovery: what a crash left behind.
//!
//! **Attribution instant (ruling: decide and document).** An open row
//! after a crash was still open at the last moment the app is known to
//! have run, so it is closed there: the *last known activity* `L` is the
//! newest timestamp the last run wrote (event starts and ends, frame
//! captures, batch opens and closes, LLM calls, sessions starts and ends),
//! clamped to now. Manual tasks are left out (they may be placed later in
//! the day) and so are rows dated after now. Every open row — shell work
//! rows, AFK gaps (`afk = 1`, any `afk_reason`) and browser rows — ends at
//! `max(its start, L)`. A row with no later evidence therefore ends at its
//! own start (zero length): nothing after it is known, so no time is
//! invented. With no instant at or before now at all (the clock went
//! backwards), every open row ends at its own start too. No gap is left
//! open, so focus is never `Ignored` after a crash. Crashed `sessions`
//! rows (anything but idle) become idle and end at `L` too.
//!
//! Recovery runs once, in [`super::Session::open`] (app launch), before
//! the first start: an idle session writes no rows and Stop closes all of
//! them, so a later open row can only come from a crash.

use rusqlite::params;

use crate::capture::frames::{LostFrames, lost_frames_on_launch};
use crate::events::EventLog;
use crate::store::Store;
use crate::time::{Clock, Millis};

use super::SessionError;

/// What [`super::Session::open`] recovered at launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LaunchRecovery {
    /// Frames lost from memory when the app last exited (report once).
    pub lost_frames: Option<LostFrames>,
    /// Orphaned open event rows closed (shell, AFK gap, browser).
    pub closed_rows: usize,
    /// The instant they were closed at (the last known activity).
    pub closed_at_ms: Option<Millis>,
    /// `sessions` rows left recording, paused or summarizing, now idle.
    pub ended_sessions: usize,
}

pub(super) fn on_launch(
    store: &Store,
    log: &mut EventLog,
    clock: &dyn Clock,
) -> Result<LaunchRecovery, SessionError> {
    // Frames first: interrupted batches failed, memory-only frames purged.
    let lost_frames = lost_frames_on_launch(store)?;
    let now = clock.now_ms();
    let open: i64 = store.conn().query_row(
        "SELECT count(*) FROM events WHERE ended_at IS NULL",
        [],
        |r| r.get(0),
    )?;
    let crashed: i64 = store.conn().query_row(
        "SELECT count(*) FROM sessions WHERE state <> 'idle'",
        [],
        |r| r.get(0),
    )?;
    if open == 0 && crashed == 0 {
        return Ok(LaunchRecovery {
            lost_frames,
            ..LaunchRecovery::default()
        });
    }
    let last = last_known_activity(store, now)?;
    let closed_rows = match last {
        Some(at) if open > 0 => log.close_open(store, at)?,
        // Nothing the last run wrote is at or before now (the clock went
        // backwards): every open row ends at its own start.
        None if open > 0 => store.conn().execute(
            "UPDATE events SET ended_at = started_at WHERE ended_at IS NULL",
            [],
        )?,
        _ => 0,
    };
    let ended_sessions = store.conn().execute(
        "UPDATE sessions SET state = 'idle', pause_reason = NULL,
                ended_at = COALESCE(ended_at, max(started_at, ?1))
         WHERE state <> 'idle'",
        params![last.unwrap_or(now)],
    )?;
    tracing::warn!(
        closed_rows,
        ended_sessions,
        closed_at_ms = ?last,
        code = "recovered_open_rows", "recovered rows left open by the last exit"
    );
    Ok(LaunchRecovery {
        lost_frames,
        closed_rows,
        closed_at_ms: last.filter(|_| closed_rows > 0),
        ended_sessions,
    })
}

/// The newest instant (≤ `now`) the last run is known to have written.
fn last_known_activity(store: &Store, now: Millis) -> Result<Option<Millis>, SessionError> {
    Ok(store.conn().query_row(
        "SELECT max(t) FROM (
           SELECT started_at AS t FROM events WHERE source <> 'manual'
           UNION ALL SELECT ended_at FROM events WHERE source <> 'manual'
           UNION ALL SELECT captured_at FROM frames
           UNION ALL SELECT opened_at FROM batches
           UNION ALL SELECT closed_at FROM batches
           UNION ALL SELECT created_at FROM llm_calls
           UNION ALL SELECT started_at FROM sessions
           UNION ALL SELECT ended_at FROM sessions
         ) WHERE t <= ?1",
        [now],
        |r| r.get(0),
    )?)
}
