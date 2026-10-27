//! When to capture the focused window (spec "Capture policy", T22, 4b, D10).
//!
//! [`CapturePolicy`] turns gate-approved focus changes into capture calls:
//!
//! * **Settle:** a [`GateDecision::Allow`] focus schedules one capture
//!   [`SETTLE_MS`] (1.5 s) later; another focus within that time cancels it,
//!   so three focus changes within a second produce one capture.
//! * **Cadence:** after the settle tick, one capture every
//!   [`CaptureConfig::period_ms`] (60 s; configurable 30-300 s) while the
//!   event stays open and [`Gate::periodic_allowed`] holds. Each sleep starts
//!   when the previous tick has finished, so the interval is the period plus
//!   that capture's duration.
//! * **Caps:** [`MAX_FRAMES_PER_EVENT`] (30) kept frames per event and
//!   [`MAX_FRAMES_PER_SESSION`] (400) per session. The frame that reaches a
//!   cap is kept, the sink is told [`CaptureError::CapReached`] once (logged
//!   at info) and no further capture is taken for that event (or session).
//! * **Dedup:** a frame whose dHash has not changed from the previous kept
//!   frame of the same event under V1's threshold
//!   ([`DEDUP_THRESHOLD`], `!has_changed(prev, cur, 0.05)`) is dropped and
//!   does not count towards the caps.
//! * **Pause (D10):** [`CapturePolicy::pause`] / [`CapturePolicy::resume`]
//!   with the five [`PauseReason`]s. Capture runs only when no reason is set;
//!   resuming one reason never clears another. While paused no capture call
//!   is made, and a frame whose capture overlapped any pause (even one
//!   already resumed: a pause epoch is compared) is discarded.
//!   Reasons live in memory only (ruling R4) and are logged at info.
//!
//! # Timing model
//!
//! Timers sleep through the S2 [`Sleeper`] trait: production passes
//! [`crate::llm::TokioSleeper`]; tests pass `crate::time::FakeTimer`
//! (`test-util`), whose sleeps complete only when the test advances the
//! shared `FakeClock`. The gate reads the same clock, so one call moves timer
//! and gate time together and no test sleeps for real. Timers are tasks
//! spawned on the current tokio runtime; called outside one, `on_focus` logs
//! an error and schedules nothing (it never panics).
//!
//! # Locking protocol (spec 4b)
//!
//! The policy lives in the session's state beside the [`Gate`] and the frame
//! sink, behind one `tokio::sync::Mutex` (Task 6's `Mutex<SessionState>`).
//! The state type implements [`CaptureHost`] to hand out those three parts.
//!
//! 1. The session calls every method of the policy **while holding** that
//!    mutex: [`CapturePolicy::on_focus`] (after the gate decided and the row
//!    was written), [`CapturePolicy::on_gate_change`] (a browser event or a
//!    helper disconnect changed the decision of the current focus),
//!    [`CapturePolicy::on_event_closed`] (the open row was closed: new focus,
//!    NoFocus, lock/idle/sleep gap, Stop), `pause`, `resume`.
//! 2. The timer is a task owned by the open event: its `JoinHandle` is stored
//!    with the event and aborted under the mutex when the event closes or is
//!    replaced (or the policy is dropped). The task holds only a `Weak`
//!    handle to the state and upgrades it just for each lock.
//! 3. A tick acquires the mutex, checks that its event is still the open one
//!    (by a token unique to each scheduled event), the gate
//!    (`gate.current()` is Allow for the settle tick, `gate.periodic_allowed()`
//!    for later ticks), the caps and the pause, records the pause epoch and
//!    the [`CaptureTarget`] (the gate's current focus: window id and
//!    class), then **releases** the mutex and its strong reference and
//!    awaits the capturer with that target.
//! 4. The JPEG decode and dHash then run on the [`BlockingExecutor`]
//!    (`spawn_blocking` in production, so the CPU work never runs on an async
//!    worker; a panicked job becomes [`CaptureError::Decode`]). The tick
//!    upgrades its `Weak` again (a session dropped meanwhile discards the
//!    frame and ends the timer), re-acquires the mutex and re-checks token,
//!    gate and pause epoch. A frame whose event closed, was replaced, lost its
//!    Allow, or overlapped a pause (even one already resumed) is discarded,
//!    and so is a frame of another window than the target's (the platform
//!    reports [`CapturedImage::window_id`]; a target with an id keeps only a
//!    frame of that id, fail closed): focus can move between the unlock and
//!    the platform's capture before its focus change reaches the session.
//!    Otherwise the tick calls [`Gate::on_capture`], applies dedup and caps
//!    and hands the frame to the sink, all under the mutex.
//!
//! Aborting covers a tick that has not reached step 3; the re-check in step 4
//! covers a tick already past an await when the event closed (abort takes
//! effect only at the task's next await). Both delivery orders therefore end
//! with zero frames after close.
//!
//! **Capture may start just after close.** On a multi-thread runtime a tick
//! that passed step 3 can call the platform capturer an instant after the
//! session closed the event (the abort lands at the tick's next await, and
//! the event can close between the unlock and the call). Such a frame is
//! always discarded in step 4 and never reaches the sink, but the capture
//! itself happens: S6's [`Capturer`] must be cheap to discard (no side
//! effects beyond producing the bytes) and must not store or log them.
//!
//! Tests inject `InlineBlocking` (`test-util`) so hashing runs on the timer
//! task and every ordering stays deterministic on a current-thread runtime;
//! one test drives the real `spawn_blocking` path with a bounded (≤ 5 s)
//! wait.
//!
//! # Plugging in
//!
//! The policy owns no `Store` (ruling R12). Task 5's `FrameStore` implements
//! [`FrameSink`] (directly, or through an adapter that also borrows the
//! session's `Store`): it receives kept
//! [`Frame`]s and capture errors under the session mutex. Task 6's session
//! implements [`CaptureHost`] for its state and passes its
//! `Arc<tokio::sync::Mutex<SessionState>>` to `on_focus`. The capture itself
//! is a caller-supplied [`Capturer`] (the platform adapter in S6; a fake in
//! tests).

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use super::dhash::{dhash_jpeg, has_changed};
use super::{CapScope, CaptureError};
use crate::BoxFuture;
use crate::events::ShellFocus;
use crate::events::gate::{Gate, GateDecision};
use crate::llm::Sleeper;
use crate::telemetry::counters;
use crate::time::Millis;

/// Delay from an allowed focus to its first capture.
pub const SETTLE_MS: u64 = 1_500;
/// Default periodic capture interval.
pub const DEFAULT_PERIOD_MS: u64 = 60_000;
/// Bounds of the configurable periodic interval.
pub const MIN_PERIOD_MS: u64 = 30_000;
pub const MAX_PERIOD_MS: u64 = 300_000;
/// Kept frames per event.
pub const MAX_FRAMES_PER_EVENT: u32 = 30;
/// Kept frames per session.
pub const MAX_FRAMES_PER_SESSION: u32 = 400;
/// V1's default `ChangeThreshold`: a frame is new when at least 5 % of its
/// dHash bits differ from the previous kept frame of the event.
pub const DEDUP_THRESHOLD: f64 = 0.05;

/// Why capture is paused (spec D10). Several can hold at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PauseReason {
    KeystoreLocked,
    SpendingCap,
    KeyMissing,
    KeyRejected,
    DiskFull,
}

impl PauseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KeystoreLocked => "keystore_locked",
            Self::SpendingCap => "spending_cap",
            Self::KeyMissing => "key_missing",
            Self::KeyRejected => "key_rejected",
            Self::DiskFull => "disk_full",
        }
    }
}

/// Timing, caps and dedup settings; [`Default`] holds the spec's values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureConfig {
    /// Focus to first capture.
    pub settle_ms: u64,
    /// Interval of periodic captures (clamped to 30-300 s by the policy).
    pub period_ms: u64,
    /// Kept frames per event.
    pub max_per_event: u32,
    /// Kept frames per session.
    pub max_per_session: u32,
    /// Minimum dHash change ratio for a frame to count as new.
    pub dedup_threshold: f64,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            settle_ms: SETTLE_MS,
            period_ms: DEFAULT_PERIOD_MS,
            max_per_event: MAX_FRAMES_PER_EVENT,
            max_per_session: MAX_FRAMES_PER_SESSION,
            dedup_threshold: DEDUP_THRESHOLD,
        }
    }
}

impl CaptureConfig {
    /// Sets the periodic interval, clamped to 30-300 s.
    pub fn with_period_ms(self, period_ms: u64) -> Self {
        Self {
            period_ms: period_ms.clamp(MIN_PERIOD_MS, MAX_PERIOD_MS),
            ..self
        }
    }
}

/// What a [`Capturer`] returns: the focused window as JPEG bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedImage {
    pub jpeg: Vec<u8>,
    pub captured_at_ms: Millis,
    /// The window actually captured, as the platform reports it (`None` when
    /// it cannot tell). A frame of an event with a window id is kept only
    /// when this is that id (fail closed).
    pub window_id: Option<u64>,
}

/// The window a capture is for: the focus the gate approved (its
/// [`ShellFocus`] when the tick checked the gate under the lock).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CaptureTarget {
    /// The platform's window id; S6 passes it to the platform so that a
    /// window focused since is refused, not captured
    /// (`CaptureRequest::window_id`).
    pub window_id: Option<u64>,
    /// The window's class (app id), for logs and platforms without ids.
    pub wm_class: Option<String>,
}

impl CaptureTarget {
    fn of(focus: Option<&ShellFocus>) -> Self {
        Self {
            window_id: focus.and_then(|f| f.window_id),
            wm_class: focus.and_then(|f| f.wm_class.clone()),
        }
    }
}

/// Captures `target`, the window the gate approved, if it still has the
/// focus. Supplied by the caller (the platform adapter; a fake in tests).
/// Called without the session mutex held.
///
/// S6: pass `target.window_id` to the platform (the GNOME extension's
/// `CaptureWindow` refuses another focused window) and fill
/// [`CapturedImage::window_id`] from what the platform captured. When the
/// platform refuses because focus has moved on, return
/// [`CaptureError::NotFocused`]: the capture is skipped without a notice.
pub trait Capturer: Send + Sync {
    fn capture(&self, target: CaptureTarget) -> BoxFuture<'_, Result<CapturedImage, CaptureError>>;
}

/// What a [`HashJob`] returns: the image with its dHash.
pub type Hashed = Result<(CapturedImage, u64), CaptureError>;

/// The CPU-bound step of a capture: decode the JPEG and compute its dHash.
pub type HashJob = Box<dyn FnOnce() -> Hashed + Send>;

/// Runs a [`HashJob`] off the async workers.
pub trait BlockingExecutor: Send + Sync {
    fn run(&self, job: HashJob) -> BoxFuture<'static, Hashed>;
}

/// Production executor: `tokio::task::spawn_blocking`. A job that panics or
/// is cancelled becomes [`CaptureError::Decode`].
#[derive(Debug, Clone, Copy, Default)]
pub struct TokioBlocking;

impl BlockingExecutor for TokioBlocking {
    fn run(&self, job: HashJob) -> BoxFuture<'static, Hashed> {
        let handle = tokio::task::spawn_blocking(job);
        Box::pin(async move {
            handle
                .await
                .unwrap_or_else(|e| Err(CaptureError::Decode(format!("hash task failed: {e}"))))
        })
    }
}

/// Test executor: runs the job inline on the timer task, so tests stay
/// deterministic on a current-thread runtime.
#[cfg(any(test, feature = "test-util"))]
#[derive(Debug, Clone, Copy, Default)]
pub struct InlineBlocking;

#[cfg(any(test, feature = "test-util"))]
impl BlockingExecutor for InlineBlocking {
    fn run(&self, job: HashJob) -> BoxFuture<'static, Hashed> {
        Box::pin(std::future::ready(job()))
    }
}

/// A kept frame of an open event, handed to the [`FrameSink`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub event_id: i64,
    pub jpeg: Vec<u8>,
    pub captured_at_ms: Millis,
    pub dhash: u64,
}

/// Receives kept frames and capture errors, under the session mutex.
pub trait FrameSink {
    /// A frame that passed every check, dedup and the caps.
    fn accept(&mut self, frame: Frame);
    /// A capture for `event_id` failed or hit a cap
    /// ([`CaptureError::CapReached`] arrives once per cap).
    fn capture_error(&mut self, event_id: i64, error: &CaptureError);
}

/// The parts of the session state a capture tick needs, borrowed together
/// under the session mutex.
pub struct CaptureParts<'a> {
    pub policy: &'a mut CapturePolicy,
    pub gate: &'a mut Gate,
    pub sink: &'a mut dyn FrameSink,
}

/// Implemented by the session state that holds the policy, the gate and the
/// frame sink behind one `tokio::sync::Mutex`.
pub trait CaptureHost: Send + 'static {
    fn capture_parts(&mut self) -> CaptureParts<'_>;
}

/// The open event the policy captures for.
struct OpenEvent {
    event_id: i64,
    /// Unique per scheduled event; a tick carrying another token is stale.
    token: u64,
    /// Frames kept for this event.
    frames: u32,
    /// dHash of the previous kept frame of this event.
    last_hash: Option<u64>,
    /// The event's timer task, aborted when the event closes.
    timer: JoinHandle<()>,
}

/// Decides when to capture; see the module docs.
pub struct CapturePolicy {
    config: CaptureConfig,
    capturer: Arc<dyn Capturer>,
    sleeper: Arc<dyn Sleeper>,
    blocking: Arc<dyn BlockingExecutor>,
    open: Option<OpenEvent>,
    next_token: u64,
    session_frames: u32,
    paused: BTreeSet<PauseReason>,
    /// Bumped by every pause; a frame whose capture began in another epoch
    /// is dropped even if capture has resumed since.
    pause_epoch: u64,
}

impl CapturePolicy {
    pub fn new(
        config: CaptureConfig,
        capturer: Arc<dyn Capturer>,
        sleeper: Arc<dyn Sleeper>,
    ) -> Self {
        Self {
            config: config.with_period_ms(config.period_ms),
            capturer,
            sleeper,
            blocking: Arc::new(TokioBlocking),
            open: None,
            next_token: 0,
            session_frames: 0,
            paused: BTreeSet::new(),
            pause_epoch: 0,
        }
    }

    /// Replaces the executor for decode + dHash ([`TokioBlocking`] by
    /// default); tests pass `InlineBlocking`.
    pub fn with_blocking(mut self, blocking: Arc<dyn BlockingExecutor>) -> Self {
        self.blocking = blocking;
        self
    }

    /// A focus was decided and its row written (`event_id`). Cancels any
    /// pending capture of the previous event; schedules the settle capture
    /// only on Allow. Call with the session mutex held; `shared` is that
    /// mutex. Outside a tokio runtime nothing is scheduled (logged at error).
    pub fn on_focus<H: CaptureHost>(
        &mut self,
        shared: &Arc<Mutex<H>>,
        event_id: i64,
        decision: GateDecision,
    ) {
        let allow = matches!(decision, GateDecision::Allow { .. });
        if allow && self.open_event() == Some(event_id) {
            // A re-announced focus of the open row keeps its timer, counts
            // and dedup state.
            return;
        }
        self.cancel_open();
        if !allow || self.session_full() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!(
                event_id,
                code = "capture_no_runtime",
                "no tokio runtime: capture not scheduled"
            );
            return;
        };
        let token = self.new_token();
        let timer = runtime.spawn(run_timer(
            Arc::downgrade(shared),
            self.sleeper.clone(),
            self.capturer.clone(),
            self.blocking.clone(),
            token,
            self.config.settle_ms,
            self.config.period_ms,
        ));
        self.open = Some(OpenEvent {
            event_id,
            token,
            frames: 0,
            last_hash: None,
            timer,
        });
    }

    /// The gate changed its decision for the current focus (a browser event
    /// or a helper disconnect). Anything but Allow (a revoked Allow) cancels
    /// every pending capture of the event. `Allow { periodic_allowed: false }`
    /// needs no call here: the next periodic tick re-checks
    /// [`Gate::periodic_allowed`] and ends the timer.
    pub fn on_gate_change(&mut self, decision: GateDecision) {
        if !matches!(decision, GateDecision::Allow { .. }) {
            self.cancel_open();
        }
    }

    /// The row `event_id` was closed: abort its timer under the mutex.
    pub fn on_event_closed(&mut self, event_id: i64) {
        if self.open_event() == Some(event_id) {
            self.cancel_open();
        }
    }

    /// Pauses capture for `reason` (logged at info).
    pub fn pause(&mut self, reason: PauseReason) {
        if self.paused.insert(reason) {
            if reason == PauseReason::KeystoreLocked {
                counters().keystore_pauses.inc();
            }
            self.pause_epoch += 1;
            tracing::info!(reason = reason.as_str(), "capture paused");
        }
    }

    /// Clears `reason` only; capture resumes when no reason is left.
    pub fn resume(&mut self, reason: PauseReason) {
        if self.paused.remove(&reason) {
            let still: Vec<&str> = self.paused.iter().map(|r| r.as_str()).collect();
            tracing::info!(
                reason = reason.as_str(),
                still_paused_for = ?still,
                "capture pause reason cleared"
            );
        }
    }

    /// True while any pause reason is set.
    pub fn is_paused(&self) -> bool {
        !self.paused.is_empty()
    }

    /// The pause reasons in effect.
    pub fn pause_reasons(&self) -> Vec<PauseReason> {
        self.paused.iter().copied().collect()
    }

    /// The event the policy is capturing for, if any.
    pub fn open_event(&self) -> Option<i64> {
        self.open.as_ref().map(|o| o.event_id)
    }

    /// Frames kept this session.
    pub fn session_frames(&self) -> u32 {
        self.session_frames
    }

    /// The session cap was reached (and reported when it was).
    fn session_full(&self) -> bool {
        self.session_frames >= self.config.max_per_session
    }

    fn new_token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    /// Aborts the open event's timer and forgets the event.
    fn cancel_open(&mut self) {
        if let Some(open) = self.open.take() {
            open.timer.abort();
        }
    }

    /// Under the lock, before capturing: may the tick carrying `token`
    /// capture now?
    fn begin_capture(&self, token: u64, kind: Tick, gate: &Gate) -> Begin {
        let Some(open) = self.open.as_ref().filter(|o| o.token == token) else {
            return Begin::Stop;
        };
        // Caps are reported when reached (in finish_capture); this only
        // guards against a tick that should no longer exist.
        if !gate_allows(kind, gate)
            || open.frames >= self.config.max_per_event
            || self.session_full()
        {
            return Begin::Stop;
        }
        if self.is_paused() {
            // No frame is taken while paused; the cadence keeps running so
            // capture picks up at the next tick after resume.
            return Begin::Skip;
        }
        Begin::Capture {
            pause_epoch: self.pause_epoch,
            target: CaptureTarget::of(gate.current_focus()),
        }
    }

    /// Under the lock again, with the capture result (and its dHash):
    /// re-checks the event, the gate and the pause, drops a frame that is not
    /// of `expected_window` (the target's id, when it had one), then dedups,
    /// counts and hands the frame to the sink. Returns whether the timer
    /// keeps running.
    #[allow(clippy::too_many_arguments)]
    fn finish_capture(
        &mut self,
        token: u64,
        kind: Tick,
        pause_epoch: u64,
        expected_window: Option<u64>,
        shot: Result<(CapturedImage, u64), CaptureError>,
        gate: &mut Gate,
        sink: &mut dyn FrameSink,
    ) -> bool {
        let paused = self.is_paused() || self.pause_epoch != pause_epoch;
        let Some(open) = self.open.as_mut().filter(|o| o.token == token) else {
            tracing::debug!("frame dropped: its event closed during the capture");
            return false;
        };
        let event_id = open.event_id;
        if !gate_allows(kind, gate) {
            tracing::debug!(event_id, "frame dropped: the gate withdrew capture");
            return false;
        }
        if paused {
            tracing::debug!(event_id, "frame dropped: capture paused since it began");
            counters().frames_skipped.inc();
            return true;
        }
        let (image, dhash) = match shot {
            Ok(shot) => shot,
            Err(CaptureError::NotFocused) => {
                tracing::debug!(event_id, "capture skipped: focus moved on");
                counters().frames_skipped.inc();
                return true;
            }
            Err(e) => {
                tracing::warn!(event_id, error = %e, code = "capture_failed", "capture failed");
                counters().frames_skipped.inc();
                sink.capture_error(event_id, &e);
                return true;
            }
        };
        if expected_window.is_some() && image.window_id != expected_window {
            // Focus moved on before the platform captured (fail closed:
            // also when it cannot say which window it captured). Ids only:
            // no title or class is logged.
            tracing::debug!(
                event_id,
                expected = ?expected_window,
                captured = ?image.window_id,
                "frame dropped: not the window the gate approved"
            );
            counters().frames_skipped.inc();
            return true;
        }
        // The current focus was captured: from now on a blur from its
        // allowing profile stops periodic capture instead of revoking it.
        gate.on_capture();
        if let Some(previous) = open.last_hash
            && !has_changed(previous, dhash, self.config.dedup_threshold)
        {
            tracing::debug!(event_id, "unchanged frame dropped");
            counters().frames_deduped.inc();
            return true;
        }
        counters().frames_captured.inc();
        open.frames += 1;
        open.last_hash = Some(dhash);
        self.session_frames += 1;
        let reached = if self.session_frames >= self.config.max_per_session {
            Some(CapScope::Session)
        } else if open.frames >= self.config.max_per_event {
            Some(CapScope::Event)
        } else {
            None
        };
        sink.accept(Frame {
            event_id,
            jpeg: image.jpeg,
            captured_at_ms: image.captured_at_ms,
            dhash,
        });
        let Some(scope) = reached else {
            return true;
        };
        tracing::info!(
            event_id,
            scope = scope.as_str(),
            "capture cap reached; no more captures for this {}",
            scope.as_str()
        );
        sink.capture_error(event_id, &CaptureError::CapReached { scope });
        false
    }
}

impl Drop for CapturePolicy {
    fn drop(&mut self) {
        self.cancel_open();
    }
}

/// The gate still allows this tick's capture.
fn gate_allows(kind: Tick, gate: &Gate) -> bool {
    match kind {
        Tick::Settle => matches!(gate.current(), Some(GateDecision::Allow { .. })),
        Tick::Periodic => gate.periodic_allowed(),
    }
}

/// Which tick of an event's timer is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tick {
    Settle,
    Periodic,
}

/// What a tick does after its first check under the lock.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Begin {
    /// Release the lock and capture `target`; the frame is kept only if the
    /// pause epoch is still `pause_epoch` afterwards and it is of `target`.
    Capture {
        pause_epoch: u64,
        target: CaptureTarget,
    },
    /// Paused: no capture this tick; the timer keeps running.
    Skip,
    /// The event closed, the gate withdrew capture or a cap holds: end the
    /// timer.
    Stop,
}

/// The timer owned by one open event (see "Locking protocol").
async fn run_timer<H: CaptureHost>(
    shared: Weak<Mutex<H>>,
    sleeper: Arc<dyn Sleeper>,
    capturer: Arc<dyn Capturer>,
    blocking: Arc<dyn BlockingExecutor>,
    token: u64,
    settle_ms: u64,
    period_ms: u64,
) {
    let (mut kind, mut delay) = (Tick::Settle, settle_ms);
    loop {
        sleeper.sleep_ms(delay).await;
        if !tick(&shared, capturer.as_ref(), blocking.as_ref(), token, kind).await {
            return;
        }
        (kind, delay) = (Tick::Periodic, period_ms);
    }
}

/// One capture attempt; returns whether the timer keeps running. The state
/// is held strongly only while locked: across the capture await the tick
/// keeps just the `Weak`, so dropping the session frees it at once.
async fn tick<H: CaptureHost>(
    shared: &Weak<Mutex<H>>,
    capturer: &dyn Capturer,
    blocking: &dyn BlockingExecutor,
    token: u64,
    kind: Tick,
) -> bool {
    let (pause_epoch, target) = {
        let Some(state) = shared.upgrade() else {
            return false;
        };
        let mut guard = state.lock().await;
        let parts = guard.capture_parts();
        match parts.policy.begin_capture(token, kind, parts.gate) {
            Begin::Capture {
                pause_epoch,
                target,
            } => (pause_epoch, target),
            Begin::Skip => {
                counters().frames_skipped.inc();
                return true;
            }
            Begin::Stop => return false,
        }
    };
    let expected_window = target.window_id;
    let started = std::time::Instant::now();
    let shot = match capturer.capture(target).await {
        Ok(image) => {
            blocking
                .run(Box::new(move || {
                    let hash = dhash_jpeg(&image.jpeg)?;
                    Ok((image, hash))
                }))
                .await
        }
        Err(e) => Err(e),
    };
    if shot.is_ok() {
        crate::telemetry::log_elapsed(crate::telemetry::SPAN_CAPTURE, started);
    }
    let Some(state) = shared.upgrade() else {
        tracing::debug!("frame dropped: the session ended during the capture");
        return false;
    };
    let mut guard = state.lock().await;
    let parts = guard.capture_parts();
    parts.policy.finish_capture(
        token,
        kind,
        pause_epoch,
        expected_window,
        shot,
        parts.gate,
        parts.sink,
    )
}

#[cfg(test)]
mod tests;
