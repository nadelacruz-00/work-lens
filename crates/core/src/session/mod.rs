//! The recording session (spec SESSION state machine, F4, 4a-4d).
//!
//! [`Session`] owns the one [`Store`] and every S4 component — [`EventLog`],
//! [`Gate`], [`CapturePolicy`] and [`FrameStore`] — behind one
//! `tokio::sync::Mutex<SessionState>` (ruling R12), wires them together and
//! runs Stop & Summarize (pass 2 → EOD draft).
//!
//! # State machine
//!
//! ```text
//! SESSION:  idle --Start--> recording --Pause--> paused --Resume/timer--> recording
//!             ^                 |  ^                 |
//!             |                 |  +--Locked/Idle/Sleep-- (auto-paused: same state,
//!             |                 |                         reason recorded)
//!             +--Stop&Summarize-+  (recording or paused -> summarizing,
//!                                   back to idle when pass 2 is done or failed)
//!   invalid: Pause from idle, Stop from idle, Start while summarizing
//!            (disabled in the UI, rejected by core with an Err and logged)
//! ```
//!
//! Any other command is rejected with [`SessionError::InvalidTransition`]
//! and logged at warn (pause from idle, stop from idle, start while
//! summarizing, ...). A timed pause resumes by itself at `until_ms`; since
//! its timer stands still while the machine is suspended, wake, unlock and
//! [`Session::status`] also resume a pause whose `until_ms` has passed.
//! Lock, idle and sleep never change the user-visible [`Phase`]: they open
//! an AFK gap in the event log and the reason is kept in memory
//! ([`SessionStatus::away`], logged at info). `sessions.state` and
//! `sessions.pause_reason` hold only the user-visible phase and the user's
//! pause reason, `user` or `user_until` (ruling R4).
//!
//! # Inputs
//!
//! Core never imports the platform crate. The caller (S6) adapts platform
//! types into [`ShellFocus`], [`SessionSignal`],
//! [`ExtensionMessage`] (browser-extension messages, checked against the
//! pairing allow-list by [`Session::on_extension`]) and the
//! helper-connected flag, and supplies the [`Capturer`], the
//! [`BatchSender`], the [`FrameKeySource`], a [`Sleeper`] and a [`Clock`].
//! Focus and browser events that arrive while not recording are not
//! written (a browser blur only ends its profile's open row); the last
//! focus is remembered and replayed (at the current time) when recording
//! starts or resumes. A pause and an AFK gap end the open shell row and
//! every open browser row at their instant: time inside them is attributed
//! to nothing.
//!
//! # Locking protocol
//!
//! Every command and input locks the session mutex once and runs the
//! component calls in order while holding it (see `wiring` for the focus
//! path). Nothing awaits under the lock except acquiring it. Awaits happen
//! outside: the frame key (keystore) is fetched before the lock is taken and
//! handed in with `FrameStore::set_frame_key`; Stop awaits in-flight uploads
//! with [`FrameStore::await_in_flight`] (which locks for itself) and runs
//! pass 2 without the lock. Timers (capture, batch window, gate wait, timed
//! pause) are tasks that hold a `Weak` to the state and lock it only to act.
//!
//! # Stop & Summarize
//!
//! Spec F4 order. Under the lock: phase `summarizing`; the open shell row is
//! closed through the gate (NoFocus) and every other open row (browser
//! rows, an AFK gap) at the Stop instant, since pass 2 counts open rows as
//! zero; the open batch is sent. Without the lock: `await_uploads` waits for
//! the uploads in flight while the queue stays open; the spilled batches
//! (including one that just failed) are retried once; `await_in_flight`
//! closes the queue and waits for the retries. One 60 s ceiling covers both
//! waits; with none left the spills are not retried. Then pass 2 runs on
//! the day (ruling R8). See `stop` for the outcomes.
//!
//! Stop is cancel-safe (spec: "cancellable → batches spill, draft
//! untouched"): [`Pass2Deps::cancel`] ends it at any await with
//! [`SummaryOutcome::Cancelled`], and dropping or aborting its future does
//! the same through a guard; either way the uploads still running are
//! failed and spilled and the session is idle again. [`Session::shutdown`]
//! (exit only) cancels a running Stop and waits for it.
//!
//! # Regenerate
//!
//! [`Session::regenerate`] (Report Studio) runs pass 2 again on a day while
//! idle, through the same path as Stop's last step: the input is built
//! under a short lock (with [`Pass2Deps::yesterday_override`] and the Merge
//! Day [`Pass2Deps::sessions`]), pass 2 runs without the lock, and a new
//! draft row is inserted; the older rows stay until one is finalized. It
//! does not change the phase. Its [`CancelToken`] ends it at any await
//! with no draft row (the pass-2 attempts made are still recorded); S6
//! holds the token so a second Regenerate cancels the first. A result that
//! arrives after a recording started (or ran and stopped) is stale and
//! dropped the same way, so it can never become the day's latest draft.
//!
//! # Spilled frames
//!
//! The session keeps one frame store for the app's life, attached to its
//! mutex from [`Session::open`], so spilled batches can be retried, counted
//! and discarded in any phase but `summarizing`, idle included
//! ([`Session::retry_spilled`], [`Session::spilled_count`],
//! [`Session::discard_spilled`]). Core retries the `failed` ones at
//! [`Session::start`] and when the keystore unlocks; S6 calls
//! `retry_spilled(RetryScope::Failed)` once after launch and on network
//! return (its trigger), and offers the user's Retry
//! (`FailedAndPermanent`) and Discard.
//!
//! # Launch recovery
//!
//! [`Session::open`] (app launch) reports frames lost from memory and
//! closes rows a crash left open at the last known activity; see
//! [`LaunchRecovery`] and the `recovery` module for the attribution rule.
//!
//! # For S6 (driving the session)
//!
//! * **Capture target.** [`Capturer::capture`] gets the window the gate
//!   approved: pass `target.window_id` to the platform
//!   (`CaptureRequest::for_window`, the extension's `CaptureWindow`), fill
//!   [`crate::capture::policy::CapturedImage::window_id`] from
//!   `CapturedFrame::window_id`, and map the platform's `NoFocus` to
//!   [`crate::capture::CaptureError::NotFocused`] (skipped, no notice).
//! * **Notices are pull-only** ([`Session::take_notices`]): drain them after
//!   each command and on a poll.
//! * **Summarising stopped** (401/402) pauses capture as `key_rejected` and
//!   pauses uploads and retries; [`Session::resume_capture`] with
//!   `KeyRejected` (the user fixed the key) resumes both.
//! * **Stop** takes a fresh [`CancelToken`] in [`Pass2Deps`] for the user's
//!   Cancel; dropping the future is safe too. [`Session::shutdown`] is for
//!   exit only.
//! * **Spills:** call [`Session::retry_spilled`] after launch and on network
//!   return; Retry and Discard map to `retry_spilled(FailedAndPermanent)`
//!   and [`Session::discard_spilled`]; the header count is
//!   [`Session::spilled_count`].
//! * **Browser extension:** for each focus/blur message from the IPC
//!   listener build a [`ExtensionMessage`] (the connection's
//!   `hostHello.browser`, profile, [`crate::pairing::PairingToken::parse`]d
//!   token, kind, url, title, ts) and call [`Session::on_extension`]; a
//!   `PairingRequest` outcome means: refresh "Profiles asking to pair". The
//!   Privacy view uses [`Session::pending_profiles`],
//!   [`Session::ignored_profiles`], [`Session::approved_profiles`],
//!   [`Session::approve_profile`] (its `UnsupportedBrowser` error is shown
//!   to the user), [`Session::ignore_profile`], [`Session::revoke_profile`]
//!   and [`Session::rename_profile`]. Rename drops the token (S12): the copy
//!   should say to rename the profile in the extension, after which it asks
//!   to pair again. See `crate::pairing`.
//! * **Phase watch:** [`Session::watch_phase`] sends every phase change,
//!   a timed pause's own end included; S6 resyncs the browser hosts on
//!   each Paused → Recording (hand-off item 3) from it.
//! * **Hide Windows:** [`Session::hide_app`] (with the local day) and
//!   [`Session::unhide_app`]. Hiding is forward-only for what is already
//!   summarised (pass-1 tasks are not rewritten): the picker copy says so.

use std::collections::BTreeSet;
use std::sync::Arc;

use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::BoxFuture;
use crate::capture::envelope::FrameKey;
use crate::capture::frames::{
    BatchSender, FrameConfig, FrameHost, FrameNotice, FrameParts, FrameStore, RetryScope,
    spilled_count,
};
use crate::capture::policy::{
    BlockingExecutor, CaptureConfig, CaptureHost, CaptureParts, CapturePolicy, Capturer,
    PauseReason, TokioBlocking,
};
use crate::eod::drafts::StoredDraft;
use crate::events::browser::BrowserOutcome;
use crate::events::gate::Gate;
use crate::events::{EventError, EventLog, SessionSignal, ShellFocus};
use crate::llm::client::LlmClient;
use crate::llm::error::LlmError;
use crate::llm::{RetryPolicy, Sleeper};
use crate::pairing::{self, Admission, BrowserProfile, ExtensionMessage, PairingError};
use crate::store::{Store, StoreError};
use crate::time::{Clock, DayRange, Millis};

mod recovery;
mod regenerate;
mod stop;
mod wiring;

pub use recovery::LaunchRecovery;

/// The user-visible session state (the `sessions.state` CHECK values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Recording,
    Paused,
    Summarizing,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Recording => "recording",
            Self::Paused => "paused",
            Self::Summarizing => "summarizing",
        }
    }
}

impl std::fmt::Display for Phase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A user command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Start,
    Pause,
    Resume,
    StopAndSummarize,
    /// [`Session::retry_spilled`].
    RetrySpilled,
    /// [`Session::discard_spilled`].
    DiscardSpilled,
    /// [`Session::regenerate`].
    Regenerate,
}

impl Command {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::StopAndSummarize => "stop_and_summarize",
            Self::RetrySpilled => "retry_spilled",
            Self::DiscardSpilled => "discard_spilled",
            Self::Regenerate => "regenerate",
        }
    }
}

impl std::fmt::Display for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why the user is away (an automatic pause: the phase does not change).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwayReason {
    Locked,
    Sleep,
    Idle,
}

impl AwayReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::Sleep => "sleep",
            Self::Idle => "idle",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// The command is not valid in the current phase (spec 1257).
    #[error("cannot {command} while {from}")]
    InvalidTransition { from: Phase, command: Command },
    #[error(transparent)]
    Event(#[from] EventError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Pairing(#[from] PairingError),
}

impl SessionError {
    /// The error is, or wraps, a full disk.
    pub fn is_disk_full(&self) -> bool {
        match self {
            Self::Store(e)
            | Self::Event(EventError::Store(e))
            | Self::Pairing(PairingError::Store(e)) => e.is_disk_full(),
            _ => false,
        }
    }
}

impl From<rusqlite::Error> for SessionError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e.into())
    }
}

/// What Stop & Summarize produced (spec F4).
#[derive(Debug)]
pub enum SummaryOutcome {
    /// Cancelled through [`Pass2Deps::cancel`] (or by [`Session::shutdown`]):
    /// the uploads still running were failed and spilled, pass 2 did not
    /// run (or its result was dropped), the draft is untouched; the pass-2
    /// attempts that reached the model are recorded with no draft id. A
    /// Regenerate whose result went stale (a recording started after it
    /// was checked) also ends here, with no draft row.
    Cancelled,
    /// Pass 2 wrote a new draft for the day.
    Drafted(StoredDraft),
    /// Nothing recorded for the day: pass 2 was not called, no draft.
    NothingRecorded,
    /// Pass 2 failed after its retries; the previous draft (if any) stays.
    Failed(LlmError),
}

/// Supplies the frame key (S6: `ensure_frame_key` on the keystore). Awaited
/// before the session lock is taken; `None` when the keystore is locked or
/// unavailable (spills then drop bytes instead of writing them).
pub trait FrameKeySource: Send + Sync {
    fn frame_key(&self) -> BoxFuture<'_, Option<FrameKey>>;
}

/// The collaborators of a session.
#[derive(Clone)]
pub struct SessionDeps {
    pub clock: Arc<dyn Clock>,
    /// Every timer and retry delay sleeps here (S2 `TokioSleeper` in
    /// production, `FakeTimer` in tests).
    pub sleeper: Arc<dyn Sleeper>,
    pub capturer: Arc<dyn Capturer>,
    pub sender: Arc<dyn BatchSender>,
    pub keys: Arc<dyn FrameKeySource>,
    /// Decode + dHash executor ([`TokioBlocking`] by default).
    pub blocking: Arc<dyn BlockingExecutor>,
    pub capture: CaptureConfig,
    pub frames: FrameConfig,
    /// The after-the-fact hidden apps at open (S6 passes the last list it
    /// stored, so a hidden browser's events are dropped from launch on,
    /// before the extension's list arrives).
    pub hidden_apps: Vec<String>,
}

impl SessionDeps {
    /// Deps with the spec's capture and frame settings and [`TokioBlocking`].
    pub fn new(
        clock: Arc<dyn Clock>,
        sleeper: Arc<dyn Sleeper>,
        capturer: Arc<dyn Capturer>,
        sender: Arc<dyn BatchSender>,
        keys: Arc<dyn FrameKeySource>,
    ) -> Self {
        Self {
            clock,
            sleeper,
            capturer,
            sender,
            keys,
            blocking: Arc::new(TokioBlocking),
            capture: CaptureConfig::default(),
            frames: FrameConfig::default(),
            hidden_apps: Vec::new(),
        }
    }
}

/// Cancels one Stop & Summarize (spec: "cancellable → batches spill, draft
/// untouched"). Clone it before handing it to [`Pass2Deps`]; `cancel` on
/// any clone ends that Stop. Use a fresh token for every Stop: a cancelled
/// token cancels at once.
#[derive(Clone)]
pub struct CancelToken(Arc<tokio::sync::watch::Sender<bool>>);

impl CancelToken {
    pub fn new() -> Self {
        Self(Arc::new(tokio::sync::watch::Sender::new(false)))
    }

    /// Cancels the Stop holding this token (idempotent).
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// Completes once [`Self::cancel`] has been called.
    pub async fn cancelled(&self) {
        let mut rx = self.0.subscribe();
        // The sender lives in `self`, so the wait cannot fail.
        let _ = rx.wait_for(|cancelled| *cancelled).await;
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("CancelToken")
            .field(&self.is_cancelled())
            .finish()
    }
}

/// What pass 2 needs besides the session's clock and sleeper (ruling R8).
pub struct Pass2Deps {
    pub client: Arc<dyn LlmClient>,
    pub retry: RetryPolicy,
    pub model: String,
    pub fallback_models: Vec<String>,
    pub never_include: Vec<String>,
    /// The local day to summarise (the caller knows the time zone).
    pub day: DayRange,
    /// Cancels this Stop or Regenerate (the user's Cancel; also used by
    /// [`Session::shutdown`] for a Stop).
    pub cancel: CancelToken,
    /// The Yesterday's Ref to send instead of the finalized one (the
    /// user's edit, stored per day: `eod::drafts::yesterday_override`).
    /// `None`, or blank text, sends the finalized reference.
    pub yesterday_override: Option<String>,
    /// Merge Day: the sessions whose rows feed pass 2 (manual rows with no
    /// session always do); `None` means every session of the day.
    pub sessions: Option<Vec<i64>>,
}

/// A snapshot of the session for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStatus {
    pub phase: Phase,
    /// The `sessions` row of the current (or last) recording.
    pub session_id: Option<i64>,
    /// When a timed pause resumes.
    pub paused_until_ms: Option<Millis>,
    /// Lock/idle/sleep auto-pause in effect (the phase is unchanged).
    pub away: Option<AwayReason>,
    /// Capture pause reasons in effect (D10, R21; the phase is unchanged).
    pub capture_paused: Vec<PauseReason>,
}

/// The `Store` and the `FrameStore` in one struct, so the capture policy's
/// sink and the frame store's [`FrameParts`] can both borrow them. As the
/// sink it also de-duplicates capturer failures and frames the store could
/// not take: one notice per failure streak (a kept, stored frame ends it).
struct Storage {
    store: Store,
    frames: FrameStore,
    capture_failing: bool,
    store_failing: bool,
    /// Notices raised by the sink itself (merged by `take_notices`).
    notices: Vec<FrameNotice>,
}

/// A browser focus the gate answered with Wait: no row yet; its timer
/// re-decides at `until_ms`.
struct Pending {
    focus: ShellFocus,
    token: u64,
    timer: Option<JoinHandle<()>>,
}

/// Everything behind the session mutex.
pub struct SessionState {
    phase: Phase,
    session_id: Option<i64>,
    paused_until: Option<Millis>,
    /// The timed pause's token and timer.
    pause_timer: Option<(u64, JoinHandle<()>)>,
    away: Option<AwayReason>,
    log: EventLog,
    gate: Gate,
    policy: CapturePolicy,
    storage: Storage,
    helper_connected: bool,
    /// The latest focus seen, replayed on start and resume.
    last_focus: Option<ShellFocus>,
    pending: Option<Pending>,
    /// The shell row written for the gate's current focus.
    current_row: Option<i64>,
    /// Apps hidden after the fact (R20); their later focuses are hidden.
    hidden_apps: BTreeSet<String>,
    /// Capture pause reasons (R21), re-applied to each new policy.
    capture_paused: BTreeSet<PauseReason>,
    /// The Stop & Summarize in progress (phase `summarizing`).
    stopping: Option<stop::Stopping>,
    next_token: u64,
    deps: SessionDeps,
    /// Every phase change is sent here ([`Session::watch_phase`]).
    phase_tx: Arc<tokio::sync::watch::Sender<Phase>>,
}

type Shared = Arc<Mutex<SessionState>>;

/// The recording session; see the module docs.
pub struct Session {
    shared: Shared,
    deps: SessionDeps,
    recovery: LaunchRecovery,
    phase_tx: Arc<tokio::sync::watch::Sender<Phase>>,
}

impl Session {
    /// Opens the session at app launch, in `idle`: recovers what a crash
    /// left behind (see [`LaunchRecovery`]) before anything is recorded.
    pub fn open(store: Store, deps: SessionDeps) -> Result<Self, SessionError> {
        let mut log = EventLog::new(deps.clock.clone());
        let recovery = recovery::on_launch(&store, &mut log, deps.clock.as_ref())?;
        let phase_tx = Arc::new(tokio::sync::watch::Sender::new(Phase::Idle));
        let state = SessionState {
            phase: Phase::Idle,
            session_id: None,
            paused_until: None,
            pause_timer: None,
            away: None,
            log,
            gate: Gate::new(deps.clock.clone()),
            policy: new_policy(&deps),
            storage: Storage {
                store,
                // One frame store for the app's life, attached below so that
                // spills can be retried before the first start (no frame is
                // fed while idle; `start` hands it each recording's id).
                frames: new_frames(0, &deps),
                capture_failing: false,
                store_failing: false,
                notices: Vec::new(),
            },
            helper_connected: false,
            last_focus: None,
            pending: None,
            current_row: None,
            hidden_apps: deps
                .hidden_apps
                .iter()
                .map(|a| a.trim())
                .filter(|a| !a.is_empty())
                .map(str::to_owned)
                .collect(),
            capture_paused: BTreeSet::new(),
            stopping: None,
            next_token: 0,
            deps: deps.clone(),
            phase_tx: phase_tx.clone(),
        };
        let shared = Arc::new(Mutex::new(state));
        match shared.try_lock() {
            Ok(mut st) => st.storage.frames.attach(&shared),
            // Unreachable: nothing else holds the new mutex yet.
            Err(_) => tracing::error!(
                code = "frame_store_missing",
                "frame store not attached: spills cannot be retried"
            ),
        }
        Ok(Self {
            shared,
            deps,
            recovery,
            phase_tx,
        })
    }

    /// The phase as it changes: every transition is sent, the timed pause's
    /// own resume (its timer, or `status`/wake/unlock finding it due)
    /// included. A watch keeps only the latest value, so a receiver that
    /// falls behind sees the newest phase with `changed()` set.
    pub fn watch_phase(&self) -> tokio::sync::watch::Receiver<Phase> {
        self.phase_tx.subscribe()
    }

    /// What launch recovery found.
    pub fn recovery(&self) -> &LaunchRecovery {
        &self.recovery
    }

    /// idle → recording: opens a `sessions` row and a fresh gate and capture
    /// policy, hands the recording to the frame store, replays the last
    /// focus and retries the spills of failed batches. Without a frame key
    /// capture is paused as [`PauseReason::KeystoreLocked`] (spec S1-2)
    /// until [`Self::resume_capture`] finds one.
    pub async fn start(&self) -> Result<(), SessionError> {
        // Rejected before the keystore is ever asked; checked again under
        // the lock that applies it.
        self.shared.lock().await.check(Command::Start)?;
        let key = self.deps.keys.frame_key().await;
        let mut st = self.shared.lock().await;
        st.check(Command::Start)?;
        st.start(&self.shared, key)
    }

    /// recording → paused, until [`Self::resume`] or, with `until_ms`, a
    /// timer at that instant. The open row is closed; nothing is recorded or
    /// captured while paused.
    pub async fn pause(&self, until_ms: Option<Millis>) -> Result<(), SessionError> {
        let mut st = self.shared.lock().await;
        st.check(Command::Pause)?;
        st.pause(&self.shared, until_ms)
    }

    /// paused → recording; the last focus is replayed at the current time.
    pub async fn resume(&self) -> Result<(), SessionError> {
        let mut st = self.shared.lock().await;
        st.check(Command::Resume)?;
        st.resume(&self.shared)
    }

    /// The current phase and auto-pause reason. A timed pause whose
    /// `until_ms` has passed (its timer was late, e.g. across a suspend)
    /// is resumed first.
    pub async fn status(&self) -> SessionStatus {
        let mut st = self.shared.lock().await;
        st.resume_if_due(&self.shared);
        SessionStatus {
            phase: st.phase,
            session_id: st.session_id,
            paused_until_ms: st.paused_until,
            away: st.away,
            capture_paused: st.policy.pause_reasons(),
        }
    }

    /// Pauses capture for `reason` (D10, R21): keystore locked, spending
    /// cap, key missing or rejected. The phase does not change; the reason
    /// holds across recordings until [`Self::resume_capture`].
    pub async fn pause_capture(&self, reason: PauseReason) {
        let mut st = self.shared.lock().await;
        st.capture_paused.insert(reason);
        st.policy.pause(reason);
    }

    /// Clears `reason` only. Clearing `key_rejected` also resumes uploads
    /// and retries, paused when summarising stopped (401/402). Clearing
    /// `keystore_locked` fetches the frame
    /// key again (outside the lock) and, when the keystore has one, hands it
    /// to the frame store and retries the spills of failed batches (a
    /// `None` keeps the key already held).
    pub async fn resume_capture(&self, reason: PauseReason) {
        // The keystore is awaited before the lock is taken.
        let key = match reason {
            PauseReason::KeystoreLocked => Some(self.deps.keys.frame_key().await),
            _ => None,
        };
        let mut st = self.shared.lock().await;
        st.capture_paused.remove(&reason);
        st.policy.resume(reason);
        if reason == PauseReason::KeyRejected {
            st.storage.frames.resume_summarising();
        }
        if let Some(key) = key {
            tracing::info!(available = key.is_some(), "frame key refreshed");
            // A None never drops a key already held (it still encrypts).
            if key.is_some() {
                st.storage.frames.set_frame_key(key);
                // The key is back: spills waiting for it can go (not during
                // Stop, which retries them itself).
                if st.phase != Phase::Summarizing
                    && let Err(e) = st.retry_spills(RetryScope::Failed, None)
                {
                    tracing::error!(error = %e, code = "retry_after_unlock_failed", "spilled batches not retried after unlock");
                }
            }
        }
    }

    /// App exit only (not close-to-tray): closes the open rows, then spills
    /// every frame held in memory (`FrameStore::spill_all_on_exit`) and ends
    /// the recording. A Stop & Summarize in progress is cancelled first
    /// (through its [`CancelToken`]) and awaited, so it can never act on a
    /// later recording; that Stop returns [`SummaryOutcome::Cancelled`]. The
    /// Stop's future must be polled (spawned) or dropped meanwhile, or this
    /// waits for it. Returns the frames spilled.
    pub async fn shutdown(&self) -> Result<usize, SessionError> {
        let stopping = self.shared.lock().await.stopping.clone();
        if let Some(stopping) = stopping {
            tracing::info!("shutdown: cancelling Stop & Summarize");
            stopping.cancel_and_wait().await;
        }
        // A key that became available since start encrypts the spill.
        let key = self.deps.keys.frame_key().await;
        let mut st = self.shared.lock().await;
        if key.is_some() {
            st.storage.frames.set_frame_key(key);
        }
        st.shutdown(&self.shared)
    }

    /// A manual task on `day` (see `EventLog::add_manual_task`); during a
    /// recording it carries the session's id.
    pub async fn add_manual_task(
        &self,
        title: &str,
        minutes: u32,
        day: &DayRange,
        at: Millis,
    ) -> Result<i64, SessionError> {
        let mut st = self.shared.lock().await;
        let st = &mut *st;
        Ok(st
            .log
            .add_manual_task(&st.storage.store, title, minutes, day, at)?)
    }

    /// A window-focus change from the shell.
    pub async fn on_focus(&self, focus: ShellFocus) -> Result<(), SessionError> {
        let mut st = self.shared.lock().await;
        st.route_focus(&self.shared, focus)
    }

    /// A focus or blur message from a browser extension, as S6 gets it
    /// from the IPC listener (see `crate::pairing`). The token is looked up
    /// in the allow-list under the lock (an unknown one is recorded as
    /// asking to pair, whatever the phase):
    /// * approved → the event is ingested (`EventLog::on_browser`) and
    ///   reaches the gate when fresh; `None` while not recording (a blur
    ///   still ends the profile's open row);
    /// * pending → `Some(BrowserOutcome::PairingRequest)`: refresh the
    ///   "Profiles asking to pair" list; nothing stored;
    /// * ignored or revoked → `None`; nothing stored;
    /// * approved but reported from another (or an unknown) browser family
    ///   than its bound one → `Some(BrowserOutcome::WrongBrowser)`, in any
    ///   phase: nothing stored, the gate never sees it (warned once);
    /// * approved, of a browser family whose app is hidden
    ///   ([`Self::hide_app`], [`Self::set_hidden_apps`]) → `None`: nothing
    ///   stored or gated until it is unhidden.
    pub async fn on_extension(
        &self,
        msg: ExtensionMessage,
    ) -> Result<Option<BrowserOutcome>, SessionError> {
        let mut st = self.shared.lock().await;
        let now = st.now();
        match pairing::admit(&st.storage.store, &msg, now)? {
            Admission::Event { event, .. } if event.token_ok && st.family_hidden(&event) => {
                tracing::debug!("browser event of a hidden browser dropped");
                Ok(None)
            }
            Admission::Event { event, .. } => st.route_browser(&self.shared, &event),
            Admission::Refused { .. } => Ok(None),
            Admission::WrongBrowser { profile } => {
                Ok(Some(BrowserOutcome::WrongBrowser { profile }))
            }
        }
    }

    /// Profiles asking to pair, oldest first (Privacy & Browser Rules).
    pub async fn pending_profiles(&self) -> Result<Vec<BrowserProfile>, SessionError> {
        let st = self.shared.lock().await;
        Ok(pairing::pending(&st.storage.store)?)
    }

    /// Ignored requests, oldest first (approve one to un-ignore it).
    pub async fn ignored_profiles(&self) -> Result<Vec<BrowserProfile>, SessionError> {
        let st = self.shared.lock().await;
        Ok(pairing::ignored(&st.storage.store)?)
    }

    /// Approved profiles, oldest first.
    pub async fn approved_profiles(&self) -> Result<Vec<BrowserProfile>, SessionError> {
        let st = self.shared.lock().await;
        Ok(pairing::approved(&st.storage.store)?)
    }

    /// Approve a profile asking to pair: its later events are stored and
    /// count as work for the gate. False when unknown, approved or revoked.
    /// `PairingError::UnsupportedBrowser` when its browser is not supported.
    /// When an approved profile of the same browser has the same name (the
    /// extension's Reset pairing gives the profile a new token), approving
    /// supersedes it like a revoke: the old profile is revoked, its open
    /// browser row ends now and the gate forgets its events.
    pub async fn approve_profile(&self, id: i64) -> Result<bool, SessionError> {
        let mut st = self.shared.lock().await;
        let now = st.now();
        match pairing::superseded_by(&st.storage.store, id)? {
            Some(old) => st.drop_profile(old, |store| pairing::approve(store, id, now)),
            None => Ok(pairing::approve(&st.storage.store, id, now)?),
        }
    }

    /// Ignore a profile asking to pair: it leaves the list; its events stay
    /// dropped. False unless pending.
    pub async fn ignore_profile(&self, id: i64) -> Result<bool, SessionError> {
        let st = self.shared.lock().await;
        Ok(pairing::ignore(&st.storage.store, id, st.now())?)
    }

    /// Revoke a profile for good: its later events are dropped (the
    /// extension needs a new token to pair again). Its open browser row ends
    /// now and the gate forgets its events; rows already stored stay. False
    /// when unknown or already revoked.
    pub async fn revoke_profile(&self, id: i64) -> Result<bool, SessionError> {
        let mut st = self.shared.lock().await;
        let now = st.now();
        st.drop_profile(id, |store| pairing::revoke(store, id, now))
    }

    /// Rename (ruling S12): the profile's token is dropped (its row
    /// deleted), so its next message asks to pair again under the name the
    /// extension then sends and must be approved again. Its open browser
    /// row ends now and the gate forgets its events. False when unknown or
    /// revoked.
    pub async fn rename_profile(&self, id: i64) -> Result<bool, SessionError> {
        let mut st = self.shared.lock().await;
        st.drop_profile(id, |store| pairing::rename(store, id))
    }

    /// A browser-extension event whose token the caller already checked.
    /// `None` while not recording (an unpaired profile's request is still
    /// reported). Test-only: S6 calls [`Self::on_extension`], which checks
    /// the token against the allow-list.
    #[cfg(test)]
    pub(crate) async fn on_browser(
        &self,
        event: crate::events::browser::BrowserEvent,
    ) -> Result<Option<BrowserOutcome>, SessionError> {
        let mut st = self.shared.lock().await;
        st.route_browser(&self.shared, &event)
    }

    /// A lock/idle/sleep signal (or its end) at `ts_ms`.
    pub async fn on_session_signal(
        &self,
        signal: SessionSignal,
        ts_ms: Millis,
    ) -> Result<(), SessionError> {
        let mut st = self.shared.lock().await;
        st.route_signal(&self.shared, signal, ts_ms)
    }

    /// Whether any browser native host is connected on the IPC socket. S6
    /// drives it from the listener's connection events: true while at least
    /// one connection that said `hostHello` is live (`IpcEvent::Connected`
    /// adds one, `IpcEvent::Disconnected` removes one). When it turns true
    /// while recording, a browser window denied as `helper_offline` is
    /// checked again, dated now; the connecting host makes the extension
    /// re-report its current tab (resync), so S6 calls nothing extra. On
    /// Start and Resume (the focus is replayed, dated now) S6 calls
    /// `IpcListener::request_resync()` so already connected hosts re-report
    /// within the gate's wait.
    pub async fn set_helper_connected(&self, connected: bool) -> Result<(), SessionError> {
        let mut st = self.shared.lock().await;
        st.set_helper_connected(&self.shared, connected)
    }

    /// The user hid `app_id` after the fact (R20): its rows of the local
    /// `day` (every session that day) and of the current recording are
    /// hidden, their frames discarded, and its later focuses are hidden
    /// until [`Self::unhide_app`]. Forward-only for what is already
    /// summarised: pass-1 tasks are not rewritten (S6's picker copy says
    /// so). A browser app (one with a `browser_family`) also hides that
    /// family's browser rows of the same span (title and URL dropped) and
    /// drops the family's extension events until it is unhidden. Returns
    /// the rows hidden.
    pub async fn hide_app(&self, app_id: &str, day: &DayRange) -> Result<usize, SessionError> {
        let mut st = self.shared.lock().await;
        st.hide_app(&self.shared, app_id, day)
    }

    /// Replaces the after-the-fact hidden list with `apps` (S6 passes the
    /// extension's persistent list after each pairing and each Privacy
    /// read, so the browser-family rule of [`Self::hide_app`] survives a
    /// restart). Rewrites no rows.
    pub async fn set_hidden_apps(&self, apps: Vec<String>) {
        let mut st = self.shared.lock().await;
        st.set_hidden_apps(apps);
    }

    /// The capture cadence (clamped to 30-300 s) the next `start` uses; the
    /// running recording keeps the cadence it started with.
    pub async fn set_capture_period_ms(&self, ms: u64) {
        let mut st = self.shared.lock().await;
        st.deps.capture = st.deps.capture.with_period_ms(ms);
    }

    /// The user took `app_id` off Hide Windows: its later focuses are
    /// recorded and captured again, and when it has the focus now it is
    /// recorded at once (a new, visible row). A browser family's events
    /// are stored again. Rows hidden before stay hidden: their titles are
    /// gone.
    pub async fn unhide_app(&self, app_id: &str) -> Result<(), SessionError> {
        let mut st = self.shared.lock().await;
        st.unhide_app(&self.shared, app_id)
    }

    /// Frame notices since the last call (capturer failures de-duplicated
    /// per failure streak). Pull-only: nothing is pushed, so S6 drains them
    /// after each command and on a poll.
    pub async fn take_notices(&self) -> Vec<FrameNotice> {
        let mut st = self.shared.lock().await;
        let mut notices = std::mem::take(&mut st.storage.notices);
        notices.extend(st.storage.frames.take_notices());
        notices
    }

    /// Sends the spilled frames of failed batches again (`scope`:
    /// [`RetryScope::Failed`] for automatic retries,
    /// [`RetryScope::FailedAndPermanent`] for the user's Retry), in any
    /// phase but `summarizing` (Stop retries them itself), idle included.
    /// The frame key is fetched first (outside the lock) when none is held;
    /// without one nothing is sent. Returns the batches sent; their results
    /// arrive as usual (tasks, notices).
    ///
    /// Core calls it at [`Self::start`] and when the keystore unlocks
    /// ([`Self::resume_capture`]). S6 calls it once after [`Self::open`]
    /// (launch) and on network return, its trigger.
    pub async fn retry_spilled(&self, scope: RetryScope) -> Result<usize, SessionError> {
        self.retry(scope, None).await
    }

    /// [`Self::retry_spilled`] for one failed or permanently failed batch
    /// (the user's Retry on that batch); 0 or 1.
    pub async fn retry_batch(&self, batch_id: i64) -> Result<usize, SessionError> {
        self.retry(RetryScope::FailedAndPermanent, Some(batch_id))
            .await
    }

    async fn retry(&self, scope: RetryScope, only: Option<i64>) -> Result<usize, SessionError> {
        let needs_key = {
            let st = self.shared.lock().await;
            st.check(Command::RetrySpilled)?;
            !st.storage.frames.has_frame_key()
        };
        let key = match needs_key {
            true => self.deps.keys.frame_key().await,
            false => None,
        };
        let mut st = self.shared.lock().await;
        st.check(Command::RetrySpilled)?;
        if key.is_some() {
            st.storage.frames.set_frame_key(key);
        }
        st.retry_spills(scope, only)
    }

    /// Purges every spilled frame now (the user's Discard), in any phase but
    /// `summarizing`. Returns the frames purged.
    pub async fn discard_spilled(&self) -> Result<usize, SessionError> {
        let mut st = self.shared.lock().await;
        st.check(Command::DiscardSpilled)?;
        let st = &mut *st;
        Ok(st.storage.frames.discard_spilled(&st.storage.store)?)
    }

    /// Purges one batch's spilled frames now (the user's Discard on that
    /// batch), in any phase but `summarizing`. Returns the frames purged.
    pub async fn discard_batch(&self, batch_id: i64) -> Result<usize, SessionError> {
        let mut st = self.shared.lock().await;
        st.check(Command::DiscardSpilled)?;
        let st = &mut *st;
        Ok(st
            .storage
            .frames
            .discard_batch(&st.storage.store, batch_id)?)
    }

    /// Frames held in memory: kept in the open batch or in an upload in
    /// flight (not yet stored as a result or spilled).
    pub async fn memory_frames(&self) -> usize {
        self.shared.lock().await.storage.frames.memory_frames()
    }

    /// Uploads running (a sealed batch, or a spilled batch sent again;
    /// the latter holds no frames in memory).
    pub async fn uploads_in_flight(&self) -> usize {
        self.shared.lock().await.storage.frames.in_flight()
    }

    /// Frames waiting encrypted (the header's "N frames waiting
    /// encrypted").
    pub async fn spilled_count(&self) -> Result<usize, SessionError> {
        let st = self.shared.lock().await;
        Ok(spilled_count(&st.storage.store)?)
    }

    /// Runs `f` on the store under the session lock.
    pub async fn with_store<R>(&self, f: impl FnOnce(&Store) -> R) -> R {
        f(&self.shared.lock().await.storage.store)
    }
}

/// "No window focused" (desktop/overview) at `ts_ms` (ruling R1).
fn nothing_focused(ts_ms: Millis) -> ShellFocus {
    ShellFocus {
        wm_class: None,
        title: None,
        window_id: None,
        hidden: false,
        hidden_reason: None,
        ts_ms,
    }
}

fn new_policy(deps: &SessionDeps) -> CapturePolicy {
    CapturePolicy::new(deps.capture, deps.capturer.clone(), deps.sleeper.clone())
        .with_blocking(deps.blocking.clone())
}

fn new_frames(session_id: i64, deps: &SessionDeps) -> FrameStore {
    FrameStore::new(
        session_id,
        deps.frames,
        deps.sender.clone(),
        deps.clock.clone(),
        deps.sleeper.clone(),
    )
}

impl SessionState {
    fn now(&self) -> Millis {
        self.deps.clock.now_ms()
    }

    /// Moves to `phase` and sends it to the phase watchers.
    fn set_phase(&mut self, phase: Phase) {
        if self.phase != phase {
            self.phase = phase;
            self.phase_tx.send_replace(phase);
        }
    }

    /// Revoke or rename profile `id` with `change`; when it changed, end the
    /// profile's open browser rows now and drop its events from the gate.
    fn drop_profile(
        &mut self,
        id: i64,
        change: impl FnOnce(&Store) -> Result<bool, PairingError>,
    ) -> Result<bool, SessionError> {
        let Some(p) = pairing::profile(&self.storage.store, id)? else {
            return Ok(false);
        };
        if !change(&self.storage.store)? {
            return Ok(false);
        }
        let now = self.now();
        self.log
            .close_open_browser_profile(&self.storage.store, &p.browser, &p.name, now)?;
        self.gate.forget_profile(&p.browser, &p.name);
        Ok(true)
    }

    fn new_token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    /// Rejects (and logs) a command the current phase does not allow.
    fn check(&self, command: Command) -> Result<(), SessionError> {
        let allowed = match command {
            Command::Start => self.phase == Phase::Idle,
            Command::Pause => self.phase == Phase::Recording,
            Command::Resume => self.phase == Phase::Paused,
            Command::StopAndSummarize => matches!(self.phase, Phase::Recording | Phase::Paused),
            // Stop owns the spills while it drains (it retries them itself).
            Command::RetrySpilled | Command::DiscardSpilled => self.phase != Phase::Summarizing,
            // Report Studio regenerates a stopped day only.
            Command::Regenerate => self.phase == Phase::Idle,
        };
        if allowed {
            return Ok(());
        }
        tracing::warn!(
            from = self.phase.as_str(),
            command = command.as_str(),
            code = "command_rejected",
            "session command rejected"
        );
        Err(SessionError::InvalidTransition {
            from: self.phase,
            command,
        })
    }

    /// Writes the phase (and the user pause reason, R4) to the `sessions`
    /// row of the current recording.
    fn write_phase(&self, phase: Phase, pause_reason: Option<&str>) -> Result<(), StoreError> {
        if let Some(id) = self.session_id {
            self.storage.store.conn().execute(
                "UPDATE sessions SET state = ?2, pause_reason = ?3 WHERE id = ?1",
                rusqlite::params![id, phase.as_str(), pause_reason],
            )?;
        }
        Ok(())
    }

    /// The sessions row and the phase change together: every store write
    /// runs in one transaction before any in-memory change, so an error
    /// leaves the session idle with no row.
    fn start(&mut self, shared: &Shared, key: Option<FrameKey>) -> Result<(), SessionError> {
        let now = self.now();
        let store = &self.storage.store;
        let id;
        {
            let tx = store.conn().unchecked_transaction()?;
            tx.execute(
                "INSERT INTO sessions(started_at, state) VALUES (?1, 'recording')",
                [now],
            )?;
            id = tx.last_insert_rowid();
            self.storage.frames.purge_expired(store)?;
            self.storage.frames.begin_session(store, id)?;
            tx.commit()?;
        }
        // Without a frame key nothing captured could be spilled safely:
        // capture pauses ("Keystore locked; capture paused", spec S1-2)
        // until resume_capture(KeystoreLocked) finds the key. A key held
        // from earlier is never dropped for a momentary None.
        match key {
            Some(key) => self.storage.frames.set_frame_key(Some(key)),
            None => {
                tracing::info!("no frame key at start: capture paused (keystore locked)");
                self.capture_paused.insert(PauseReason::KeystoreLocked);
            }
        }
        // The previous recording's policy and gate are dropped here (their
        // timers abort); the frame store carries over (uploads and retries
        // in flight finish into it).
        self.storage.capture_failing = false;
        self.storage.store_failing = false;
        self.policy = new_policy(&self.deps);
        for reason in &self.capture_paused {
            self.policy.pause(*reason);
        }
        self.gate = Gate::new(self.deps.clock.clone());
        self.log.set_session(Some(id));
        self.cancel_pending();
        self.current_row = None;
        self.away = None;
        self.session_id = Some(id);
        self.set_phase(Phase::Recording);
        tracing::info!(session_id = id, "recording started");
        self.replay_after_transition(shared);
        if let Err(e) = self.retry_spills(RetryScope::Failed, None) {
            tracing::error!(error = %e, code = "retry_at_start_failed", "spilled batches not retried at start");
        }
        Ok(())
    }

    /// Retries the spills of `scope` under the lock; logged when any is sent.
    fn retry_spills(
        &mut self,
        scope: RetryScope,
        only: Option<i64>,
    ) -> Result<usize, SessionError> {
        let frames = &mut self.storage.frames;
        let sent = match only {
            Some(id) => frames.retry_batch(&self.storage.store, id)?,
            None => frames.retry_spilled(&self.storage.store, scope)?,
        };
        if sent > 0 {
            tracing::info!(batches = sent, "spilled batches retried");
        }
        Ok(sent)
    }

    /// Replays the last focus once a transition has committed; an error is
    /// logged (the transition stands; the next focus records again).
    fn replay_after_transition(&mut self, shared: &Shared) {
        if let Err(e) = self.replay_focus(shared) {
            tracing::error!(error = %e, code = "focus_replay_failed", "last focus not replayed");
        }
    }

    /// App exit, under the lock: no timer or capture left, open rows
    /// closed, then every frame in memory spilled; the recording ends.
    fn shutdown(&mut self, shared: &Shared) -> Result<usize, SessionError> {
        let now = self.now();
        self.set_pause_timer(None);
        self.paused_until = None;
        self.end_focus(shared)?;
        self.log.close_open(&self.storage.store, now)?;
        let spilled = self.storage.frames.spill_all_on_exit(&self.storage.store)?;
        if let Some(id) = self.session_id.filter(|_| self.phase != Phase::Idle) {
            self.storage.store.conn().execute(
                "UPDATE sessions SET state = 'idle', pause_reason = NULL,
                        ended_at = COALESCE(ended_at, ?2)
                 WHERE id = ?1",
                rusqlite::params![id, now],
            )?;
        }
        self.set_phase(Phase::Idle);
        self.away = None;
        self.log.set_session(None);
        tracing::info!(
            frames = spilled,
            "shut down: open rows closed, frames spilled"
        );
        Ok(spilled)
    }

    fn pause(&mut self, shared: &Shared, until_ms: Option<Millis>) -> Result<(), SessionError> {
        let reason = if until_ms.is_some() {
            "user_until"
        } else {
            "user"
        };
        // Close the open rows (shell and browser), then write the row; if
        // any fails, recording goes on (the focus is replayed) and the
        // phase stays recording.
        let now = self.now();
        let committed = self
            .end_focus(shared)
            .and_then(|()| {
                self.log.close_open_browser(&self.storage.store, now)?;
                Ok(())
            })
            .and_then(|()| Ok(self.write_phase(Phase::Paused, Some(reason))?));
        if let Err(e) = committed {
            self.replay_after_transition(shared);
            return Err(e);
        }
        self.set_phase(Phase::Paused);
        self.paused_until = until_ms;
        if let Some(until) = until_ms {
            let delay = u64::try_from(until.saturating_sub(self.now())).unwrap_or(0);
            let token = self.new_token();
            let timer = self.spawn_timer(shared, delay, "pause", move |st, shared| {
                st.on_pause_elapsed(shared, token)
            });
            self.set_pause_timer(timer.map(|t| (token, t)));
        }
        tracing::info!(reason, until_ms, "recording paused");
        Ok(())
    }

    fn resume(&mut self, shared: &Shared) -> Result<(), SessionError> {
        self.write_phase(Phase::Recording, None)?;
        self.set_pause_timer(None);
        self.paused_until = None;
        self.set_phase(Phase::Recording);
        tracing::info!("recording resumed");
        self.replay_after_transition(shared);
        Ok(())
    }

    /// The timed pause `token` is over: resume unless it was resumed or
    /// replaced meanwhile.
    fn on_pause_elapsed(&mut self, shared: &Shared, token: u64) -> Result<(), SessionError> {
        if self.phase != Phase::Paused || self.pause_timer.as_ref().map(|(t, _)| *t) != Some(token)
        {
            return Ok(());
        }
        tracing::info!("timed pause over");
        self.pause_timer = None;
        self.resume(shared)
    }

    /// A timed pause is over when `until_ms` has passed, whatever its timer
    /// says: the timer sleeps on a monotonic clock that stands still while
    /// the machine is suspended, so after a suspend it fires late (M3).
    /// Checked on wake and unlock and in `status`; the timer is the
    /// fallback.
    fn resume_if_due(&mut self, shared: &Shared) {
        let due = self.phase == Phase::Paused
            && self.paused_until.is_some_and(|until| until <= self.now());
        if !due {
            return;
        }
        tracing::info!("timed pause over (its timer was late)");
        if let Err(e) = self.resume(shared) {
            tracing::error!(error = %e, code = "pause_resume_failed", "timed pause not resumed");
        }
    }

    /// Replaces the timed-pause timer, aborting the previous one.
    fn set_pause_timer(&mut self, timer: Option<(u64, JoinHandle<()>)>) {
        if let Some((_, old)) = std::mem::replace(&mut self.pause_timer, timer) {
            old.abort();
        }
    }

    /// Routes the last focus again, dated now (start, resume).
    fn replay_focus(&mut self, shared: &Shared) -> Result<(), SessionError> {
        match self.last_focus.clone() {
            Some(focus) => {
                let ts_ms = self.now();
                self.decide_and_write(shared, ShellFocus { ts_ms, ..focus })
            }
            None => Ok(()),
        }
    }

    /// Closes the open shell row and stops capture: a "nothing focused"
    /// through the gate (pause, Stop).
    fn end_focus(&mut self, shared: &Shared) -> Result<(), SessionError> {
        let nothing = nothing_focused(self.now());
        self.decide_and_write(shared, nothing)
    }

    /// A task that sleeps `delay_ms` on the session's sleeper, then locks
    /// the state (holding only a `Weak` while it waits) and runs `on_fire`.
    fn spawn_timer<F>(
        &self,
        shared: &Shared,
        delay_ms: u64,
        what: &'static str,
        on_fire: F,
    ) -> Option<JoinHandle<()>>
    where
        F: FnOnce(&mut SessionState, &Shared) -> Result<(), SessionError> + Send + 'static,
    {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!(
                what,
                code = "timer_no_runtime",
                "no tokio runtime: timer not armed"
            );
            return None;
        };
        let weak = Arc::downgrade(shared);
        let sleeper = self.deps.sleeper.clone();
        Some(runtime.spawn(async move {
            sleeper.sleep_ms(delay_ms).await;
            let Some(shared) = weak.upgrade() else {
                return;
            };
            let mut st = shared.lock().await;
            if let Err(e) = on_fire(&mut st, &shared) {
                tracing::error!(what, error = %e, code = "timer_failed", "session timer failed");
            }
        }))
    }
}

impl CaptureHost for SessionState {
    fn capture_parts(&mut self) -> CaptureParts<'_> {
        CaptureParts {
            policy: &mut self.policy,
            gate: &mut self.gate,
            sink: &mut self.storage,
        }
    }
}

impl FrameHost for SessionState {
    fn frame_parts(&mut self) -> FrameParts<'_> {
        FrameParts {
            frames: &mut self.storage.frames,
            store: &self.storage.store,
        }
    }

    /// 401/402 (spec): uploads and retries are paused by the frame store;
    /// capture pauses as `key_rejected` until `resume_capture(KeyRejected)`
    /// (the user fixed the key), which resumes both.
    fn summarising_stopped(&mut self) {
        tracing::warn!(
            code = "key_rejected_pause",
            "summarising stopped: capture paused (key rejected)"
        );
        self.capture_paused.insert(PauseReason::KeyRejected);
        self.policy.pause(PauseReason::KeyRejected);
    }
}

#[cfg(test)]
mod tests;
