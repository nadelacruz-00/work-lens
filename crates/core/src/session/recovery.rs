//! Launch recovery: what a crash left behind.

use crate::capture::frames::LostFrames;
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
    let _ = (store, log, clock);
    Ok(LaunchRecovery::default())
}
