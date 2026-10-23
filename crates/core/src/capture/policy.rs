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
//!   with the four [`PauseReason`]s. Capture runs only when no reason is set;
//!   resuming one reason never clears another. While paused no capture call
//!   is made and a frame that arrives after a pause began is discarded.
//!   Reasons live in memory only (ruling R4) and are logged at info.
//!
//! # Timing model
//!
//! Timers sleep through the S2 [`Sleeper`] trait: production passes
//! [`crate::llm::TokioSleeper`]; tests pass `crate::time::FakeTimer`
//! (`test-util`), whose sleeps complete only when the test advances the
//! shared `FakeClock`. The gate reads the same clock, so one call moves timer
//! and gate time together and no test sleeps for real. Timers are tasks
//! spawned with `tokio::spawn`, so `on_focus` must run inside a tokio
//! runtime.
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
//!    replaced. The task holds only a `Weak` handle to the state.
//! 3. A tick acquires the mutex, checks that its event is still the open one
//!    (by a token unique to each scheduled event), that capture is not paused, the
//!    caps, and the gate (`gate.current()` is Allow for the settle tick,
//!    `gate.periodic_allowed()` for later ticks), then **releases** the mutex
//!    and awaits the capturer.
//! 4. With the frame in hand it decodes and hashes it (outside the lock, on
//!    the timer task), re-acquires the
//!    mutex and re-checks token, pause and gate. A frame whose event closed,
//!    was replaced or lost its Allow while the capture was in flight is
//!    discarded; otherwise it calls [`Gate::on_capture`], applies dedup and
//!    caps and hands the frame to the sink, all under the mutex.
//!
//! Aborting covers a tick that has not reached step 3; the re-check in step 4
//! covers a tick already past an await when the event closed (abort takes
//! effect only at the task's next await). Both delivery orders therefore end
//! with zero frames after close.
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
use crate::events::gate::{Gate, GateDecision};
use crate::llm::Sleeper;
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
}

impl PauseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KeystoreLocked => "keystore_locked",
            Self::SpendingCap => "spending_cap",
            Self::KeyMissing => "key_missing",
            Self::KeyRejected => "key_rejected",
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
}

/// Captures the focused window. Supplied by the caller (the platform adapter;
/// a fake in tests). Called without the session mutex held.
pub trait Capturer: Send + Sync {
    fn capture(&self) -> BoxFuture<'_, Result<CapturedImage, CaptureError>>;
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
    open: Option<OpenEvent>,
    next_token: u64,
    session_frames: u32,
    paused: BTreeSet<PauseReason>,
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
            open: None,
            next_token: 0,
            session_frames: 0,
            paused: BTreeSet::new(),
        }
    }

    /// A focus was decided and its row written (`event_id`). Cancels any
    /// pending capture of the previous event; schedules the settle capture
    /// only on Allow. Call with the session mutex held; `shared` is that
    /// mutex.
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
        let token = self.new_token();
        let timer = tokio::spawn(run_timer(
            Arc::downgrade(shared),
            self.sleeper.clone(),
            self.capturer.clone(),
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
        Begin::Capture
    }

    /// Under the lock again, with the capture result (and its dHash):
    /// re-checks the event, the gate and the pause, then dedups, counts and
    /// hands the frame to the sink. Returns whether the timer keeps running.
    fn finish_capture(
        &mut self,
        token: u64,
        kind: Tick,
        shot: Result<(CapturedImage, u64), CaptureError>,
        gate: &mut Gate,
        sink: &mut dyn FrameSink,
    ) -> bool {
        let paused = self.is_paused();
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
            tracing::debug!(event_id, "frame dropped: capture was paused meanwhile");
            return true;
        }
        let (image, dhash) = match shot {
            Ok(shot) => shot,
            Err(e) => {
                tracing::warn!(event_id, error = %e, "capture failed");
                sink.capture_error(event_id, &e);
                return true;
            }
        };
        // The current focus was captured: from now on a blur from its
        // allowing profile stops periodic capture instead of revoking it.
        gate.on_capture();
        if let Some(previous) = open.last_hash
            && !has_changed(previous, dhash, self.config.dedup_threshold)
        {
            tracing::debug!(event_id, "unchanged frame dropped");
            return true;
        }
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Begin {
    /// Release the lock and capture.
    Capture,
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
    token: u64,
    settle_ms: u64,
    period_ms: u64,
) {
    let (mut kind, mut delay) = (Tick::Settle, settle_ms);
    loop {
        sleeper.sleep_ms(delay).await;
        if !tick(&shared, capturer.as_ref(), token, kind).await {
            return;
        }
        (kind, delay) = (Tick::Periodic, period_ms);
    }
}

/// One capture attempt; returns whether the timer keeps running.
async fn tick<H: CaptureHost>(
    shared: &Weak<Mutex<H>>,
    capturer: &dyn Capturer,
    token: u64,
    kind: Tick,
) -> bool {
    let Some(state) = shared.upgrade() else {
        return false;
    };
    {
        let mut guard = state.lock().await;
        let parts = guard.capture_parts();
        match parts.policy.begin_capture(token, kind, parts.gate) {
            Begin::Capture => {}
            Begin::Skip => return true,
            Begin::Stop => return false,
        }
    }
    let shot = capturer.capture().await.and_then(|image| {
        let hash = dhash_jpeg(&image.jpeg)?;
        Ok((image, hash))
    });
    let mut guard = state.lock().await;
    let parts = guard.capture_parts();
    parts
        .policy
        .finish_capture(token, kind, shot, parts.gate, parts.sink)
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use image::{DynamicImage, Rgb, RgbImage};
    use tokio::sync::Semaphore;

    use super::*;
    use crate::capture::CapScope;
    use crate::events::ShellFocus;
    use crate::events::browser::{BrowserEvent, BrowserKind};
    use crate::time::{Clock, FakeClock, FakeTimer};

    const T0: Millis = 1_800_000_000_000;

    fn encode(img: RgbImage) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
            .encode_image(&DynamicImage::ImageRgb8(img))
            .unwrap();
        bytes
    }

    /// A flat white frame (dHash 0).
    fn plain() -> Vec<u8> {
        static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
        BYTES
            .get_or_init(|| encode(RgbImage::from_pixel(64, 64, Rgb([255, 255, 255]))))
            .clone()
    }

    /// Black 8 px stripes every 16 px: far from `plain` in dHash.
    fn stripes() -> Vec<u8> {
        static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
        BYTES
            .get_or_init(|| {
                encode(RgbImage::from_fn(64, 64, |x, _| {
                    if x % 16 < 8 {
                        Rgb([0, 0, 0])
                    } else {
                        Rgb([255, 255, 255])
                    }
                }))
            })
            .clone()
    }

    /// Returns its frames in turn (cycling); optionally holds every call
    /// until the test adds a permit to `hold`.
    struct FakeCapturer {
        clock: FakeClock,
        frames: Vec<Vec<u8>>,
        calls: AtomicUsize,
        hold: Option<Arc<Semaphore>>,
    }

    impl FakeCapturer {
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Capturer for FakeCapturer {
        fn capture(&self) -> BoxFuture<'_, Result<CapturedImage, CaptureError>> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            let jpeg = self.frames[n % self.frames.len()].clone();
            let at = self.clock.now_ms();
            let hold = self.hold.clone();
            Box::pin(async move {
                if let Some(h) = hold {
                    h.acquire().await.unwrap().forget();
                }
                Ok(CapturedImage {
                    jpeg,
                    captured_at_ms: at,
                })
            })
        }
    }

    #[derive(Default)]
    struct RecordingSink {
        frames: Vec<Frame>,
        errors: Vec<(i64, CaptureError)>,
    }

    impl FrameSink for RecordingSink {
        fn accept(&mut self, frame: Frame) {
            self.frames.push(frame);
        }
        fn capture_error(&mut self, event_id: i64, error: &CaptureError) {
            self.errors.push((event_id, error.clone()));
        }
    }

    /// Session-shaped state: policy, gate and sink behind one mutex.
    struct State {
        policy: CapturePolicy,
        gate: Gate,
        sink: RecordingSink,
    }

    impl CaptureHost for State {
        fn capture_parts(&mut self) -> CaptureParts<'_> {
            CaptureParts {
                policy: &mut self.policy,
                gate: &mut self.gate,
                sink: &mut self.sink,
            }
        }
    }

    struct Harness {
        shared: Arc<Mutex<State>>,
        timer: FakeTimer,
        capturer: Arc<FakeCapturer>,
    }

    fn harness_with(frames: Vec<Vec<u8>>, hold: Option<Arc<Semaphore>>) -> Harness {
        let clock = FakeClock::new(T0);
        let timer = FakeTimer::new(clock.clone());
        let capturer = Arc::new(FakeCapturer {
            clock: clock.clone(),
            frames,
            calls: AtomicUsize::new(0),
            hold,
        });
        let policy = CapturePolicy::new(
            CaptureConfig::default(),
            capturer.clone(),
            Arc::new(timer.clone()),
        );
        let state = State {
            policy,
            gate: Gate::new(Arc::new(clock)),
            sink: RecordingSink::default(),
        };
        Harness {
            shared: Arc::new(Mutex::new(state)),
            timer,
            capturer,
        }
    }

    /// Alternating, clearly different frames: dedup never drops them.
    fn harness() -> Harness {
        harness_with(vec![plain(), stripes()], None)
    }

    fn win(class: &str, title: &str, id: u64, ts: Millis) -> ShellFocus {
        ShellFocus {
            wm_class: Some(class.into()),
            title: Some(title.into()),
            window_id: Some(id),
            hidden: false,
            hidden_reason: None,
            ts_ms: ts,
        }
    }

    fn browser_ev(kind: BrowserKind, ts: Millis) -> BrowserEvent {
        BrowserEvent {
            profile: "Work".into(),
            token_ok: true,
            kind,
            url: None,
            title: (kind == BrowserKind::Focus).then(|| "New Tab".to_string()),
            ts_ms: ts,
        }
    }

    /// Lets every ready task run (current-thread runtime: spawned tasks run
    /// while the test task yields; nothing here waits on real time).
    async fn run_ready() {
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
    }

    impl Harness {
        fn now(&self) -> Millis {
            self.timer.clock().now_ms()
        }

        /// Session step: the gate decides a shell focus of `class`/`title`,
        /// the row `event_id` is written, and the decision goes to the policy.
        async fn focus_as(&self, event_id: i64, f: ShellFocus) -> GateDecision {
            let d = {
                let mut guard = self.shared.lock().await;
                let st = &mut *guard;
                let d = st.gate.decide(&f, true);
                st.policy.on_focus(&self.shared, event_id, d);
                d
            };
            // The new timer task starts (and arms its settle sleep) now.
            run_ready().await;
            d
        }

        /// A non-browser work window: always Allow with periodic capture.
        async fn focus(&self, event_id: i64) -> GateDecision {
            let f = win(
                "code",
                &format!("file {event_id}.rs"),
                event_id as u64,
                self.now(),
            );
            self.focus_as(event_id, f).await
        }

        async fn advance(&self, ms: Millis) {
            self.timer.advance_ms(ms);
            run_ready().await;
        }

        async fn frames(&self) -> Vec<Frame> {
            self.shared.lock().await.sink.frames.clone()
        }

        async fn errors(&self) -> Vec<(i64, CaptureError)> {
            self.shared.lock().await.sink.errors.clone()
        }

        /// A browser window allowed by its work profile's focus event 80 ms
        /// after the shell focus; the row is written and the policy told then.
        async fn browser_allowed(&self, event_id: i64) {
            let f = win(
                "firefox",
                "New Tab — Mozilla Firefox",
                event_id as u64,
                self.now(),
            );
            assert!(matches!(
                self.focus_as(event_id, f).await,
                GateDecision::Wait { .. }
            ));
            self.timer.advance_ms(80);
            {
                let mut guard = self.shared.lock().await;
                let st = &mut *guard;
                let ev = browser_ev(BrowserKind::Focus, self.now());
                let d = st.gate.on_browser_event(&ev);
                assert_eq!(
                    d,
                    Some(GateDecision::Allow {
                        periodic_allowed: true
                    })
                );
                st.policy.on_focus(&self.shared, event_id, d.unwrap());
            }
            run_ready().await;
        }

        /// The work profile's browser event reaches the gate only (the policy
        /// is deliberately not told), returning the gate's change.
        async fn gate_only(&self, kind: BrowserKind) -> Option<GateDecision> {
            let ev = browser_ev(kind, self.now());
            self.shared.lock().await.gate.on_browser_event(&ev)
        }

        async fn close(&self, event_id: i64) {
            self.shared.lock().await.policy.on_event_closed(event_id);
        }
    }

    // ---- settle (T22) ----

    #[tokio::test]
    async fn three_focus_changes_within_one_second_capture_once() {
        let h = harness();
        h.focus(1).await;
        h.advance(400).await;
        h.focus(2).await;
        h.advance(400).await;
        h.focus(3).await;
        // 1.5 s after the first focus: its settle was cancelled.
        h.advance(700).await;
        assert_eq!(h.capturer.calls(), 0);
        // 1.5 s after the last focus.
        h.advance(799).await;
        assert_eq!(h.capturer.calls(), 0, "not before the settle delay");
        h.advance(1).await;
        assert_eq!(h.capturer.calls(), 1);
        let frames = h.frames().await;
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].event_id, 3);
        assert_eq!(frames[0].captured_at_ms, T0 + 800 + 1_500);
    }

    // ---- cadence ----

    #[tokio::test]
    async fn captures_every_60_seconds_while_the_event_stays_open() {
        let h = harness();
        h.focus(7).await;
        h.advance(1_500).await;
        assert_eq!(h.capturer.calls(), 1, "settle capture");
        for n in 1..=4 {
            h.advance(59_999).await;
            assert_eq!(h.capturer.calls(), n, "not before 60 s");
            h.advance(1).await;
            assert_eq!(h.capturer.calls(), n + 1, "tick {n}");
        }
        let at: Vec<Millis> = h.frames().await.iter().map(|f| f.captured_at_ms).collect();
        let settle = T0 + 1_500;
        assert_eq!(at, (0..5).map(|k| settle + k * 60_000).collect::<Vec<_>>());
        // Closing the event ends the cadence.
        h.close(7).await;
        h.advance(300_000).await;
        assert_eq!(h.capturer.calls(), 5);
        assert_eq!(h.timer.armed(), 0);
    }

    // ---- gate decisions (obligations: NoFocus and Deny never schedule) ----

    #[tokio::test]
    async fn deny_no_focus_and_wait_never_schedule_a_capture() {
        let h = harness();
        // An allowed focus first: the next (denied) focus cancels its settle.
        h.focus(1).await;
        h.advance(500).await;
        let hidden = ShellFocus {
            hidden: true,
            ..win("keepassxc", "Passwords", 2, h.now())
        };
        assert!(matches!(
            h.focus_as(2, hidden).await,
            GateDecision::Deny { .. }
        ));
        h.advance(500).await;
        let no_focus = ShellFocus {
            wm_class: None,
            title: None,
            window_id: None,
            hidden: false,
            hidden_reason: None,
            ts_ms: h.now(),
        };
        assert_eq!(h.focus_as(3, no_focus).await, GateDecision::NoFocus);
        h.advance(500).await;
        // A browser window without its event yet: the gate waits.
        let browser = win("firefox", "Inbox — Mozilla Firefox", 4, h.now());
        assert!(matches!(
            h.focus_as(4, browser).await,
            GateDecision::Wait { .. }
        ));
        h.advance(1_500).await;
        h.advance(60_000).await;
        h.advance(60_000).await;
        assert_eq!(h.capturer.calls(), 0);
        assert_eq!(h.timer.armed(), 0);
        assert!(h.frames().await.is_empty());
    }

    #[tokio::test]
    async fn settle_rechecks_the_gate_under_the_lock_and_skips_a_revoked_allow() {
        let h = harness();
        h.browser_allowed(1).await;
        h.advance(40).await;
        // The allowing profile blurs before the first capture: Allow revoked.
        assert!(matches!(
            h.gate_only(BrowserKind::Blur).await,
            Some(GateDecision::Deny { .. })
        ));
        h.advance(1_500).await;
        h.advance(60_000).await;
        assert_eq!(h.capturer.calls(), 0, "the settle tick saw the Deny");
        assert!(h.frames().await.is_empty());
    }

    #[tokio::test]
    async fn periodic_tick_stops_when_the_gate_withdraws_periodic_capture() {
        let h = harness();
        h.focus(1).await;
        h.advance(1_500).await;
        h.advance(60_000).await;
        assert_eq!(h.capturer.calls(), 2);
        // Drive the gate alone into Allow { periodic_allowed: false } (an
        // event-allowed, captured browser focus whose profile then blurs),
        // without telling the policy: only the tick's re-check can stop it.
        {
            let mut guard = h.shared.lock().await;
            let f = win("firefox", "New Tab — Mozilla Firefox", 9, h.now());
            assert!(matches!(
                guard.gate.decide(&f, true),
                GateDecision::Wait { .. }
            ));
            let ev = browser_ev(BrowserKind::Focus, h.now());
            assert!(guard.gate.on_browser_event(&ev).is_some());
            guard.gate.on_capture();
            let blur = browser_ev(BrowserKind::Blur, h.now());
            assert_eq!(
                guard.gate.on_browser_event(&blur),
                Some(GateDecision::Allow {
                    periodic_allowed: false
                })
            );
        }
        for _ in 0..3 {
            h.advance(60_000).await;
        }
        assert_eq!(h.capturer.calls(), 2, "periodic capture stopped");
        assert_eq!(h.timer.armed(), 0, "the timer ended");
    }

    #[tokio::test]
    async fn settle_capture_reports_on_capture_to_the_gate() {
        let h = harness();
        h.browser_allowed(1).await;
        h.advance(1_500).await;
        assert_eq!(h.capturer.calls(), 1);
        // After a capture the allowing profile's blur only stops periodic
        // capture; before one it would revoke the Allow (Deny).
        h.advance(100).await;
        assert_eq!(
            h.gate_only(BrowserKind::Blur).await,
            Some(GateDecision::Allow {
                periodic_allowed: false
            })
        );
        h.advance(60_000).await;
        assert_eq!(h.capturer.calls(), 1);
    }

    // ---- 4b: periodic capture vs closing the event, both orders ----

    /// Order 1, close before tick: the tick is parked at the lock
    /// acquisition while the session (holding the lock) closes the event.
    #[tokio::test]
    async fn close_before_tick_takes_no_capture_after_close() {
        let h = harness();
        h.focus(1).await;
        h.advance(1_500).await;
        assert_eq!(h.capturer.calls(), 1);
        let mut guard = h.shared.lock().await;
        // The 60 s tick fires and blocks on the session mutex.
        h.advance(60_000).await;
        assert_eq!(h.timer.armed(), 0, "the tick is past its sleep");
        assert_eq!(h.capturer.calls(), 1, "parked at the lock");
        guard.policy.on_event_closed(1);
        drop(guard);
        run_ready().await;
        for _ in 0..3 {
            h.advance(60_000).await;
        }
        assert_eq!(h.capturer.calls(), 1, "zero captures after close");
        assert_eq!(h.frames().await.len(), 1);
        assert_eq!(h.timer.armed(), 0);
    }

    /// Order 2, tick before close: the tick passed its checks and is inside
    /// the capture call when the event closes; its frame is dropped.
    #[tokio::test]
    async fn tick_before_close_drops_the_in_flight_frame() {
        let hold = Arc::new(Semaphore::new(0));
        let h = harness_with(vec![plain(), stripes()], Some(hold.clone()));
        h.focus(1).await;
        h.advance(1_500).await;
        hold.add_permits(1);
        run_ready().await;
        assert_eq!(h.frames().await.len(), 1);
        h.advance(60_000).await;
        assert_eq!(h.capturer.calls(), 2, "second capture in flight");
        h.close(1).await;
        hold.add_permits(1);
        run_ready().await;
        for _ in 0..3 {
            h.advance(60_000).await;
        }
        assert_eq!(h.capturer.calls(), 2, "zero captures after close");
        assert_eq!(h.frames().await.len(), 1, "the in-flight frame was dropped");
        assert_eq!(h.timer.armed(), 0);
    }

    /// A tick that is already past its last await when the event closes
    /// (abort lands too late on a multi-thread runtime) re-checks its token
    /// under the lock and drops the frame, also when another event opened.
    #[tokio::test]
    async fn frame_returning_after_its_event_closed_is_dropped_under_the_lock() {
        let h = harness();
        h.focus(1).await;
        let mut guard = h.shared.lock().await;
        let st = &mut *guard;
        let token = st.policy.open.as_ref().unwrap().token;
        assert_eq!(
            st.policy.begin_capture(token, Tick::Settle, &st.gate),
            Begin::Capture
        );
        st.policy.on_event_closed(1);
        let image = CapturedImage {
            jpeg: stripes(),
            captured_at_ms: T0,
        };
        let hash = crate::capture::dhash::dhash_jpeg(&image.jpeg).unwrap();
        let keep_running = st.policy.finish_capture(
            token,
            Tick::Settle,
            Ok((image.clone(), hash)),
            &mut st.gate,
            &mut st.sink,
        );
        assert!(!keep_running);
        // A new event is open now; the old tick's frame is not its frame.
        drop(guard);
        h.focus(2).await;
        let mut guard = h.shared.lock().await;
        let st = &mut *guard;
        let keep_running = st.policy.finish_capture(
            token,
            Tick::Settle,
            Ok((image, hash)),
            &mut st.gate,
            &mut st.sink,
        );
        assert!(!keep_running);
        assert!(st.sink.frames.is_empty());
        assert_eq!(st.policy.session_frames(), 0);
    }

    #[tokio::test]
    async fn gate_change_away_from_allow_cancels_the_pending_capture() {
        let h = harness();
        h.browser_allowed(1).await;
        assert_eq!(h.timer.armed(), 1);
        h.advance(40).await;
        // Session step: a revoking blur reaches the gate, then the policy.
        {
            let mut guard = h.shared.lock().await;
            let st = &mut *guard;
            let d = st
                .gate
                .on_browser_event(&browser_ev(BrowserKind::Blur, h.now()))
                .unwrap();
            assert!(matches!(d, GateDecision::Deny { .. }));
            st.policy.on_gate_change(d);
        }
        run_ready().await;
        assert_eq!(h.timer.armed(), 0, "the settle timer was aborted");
        h.advance(1_500).await;
        assert_eq!(h.capturer.calls(), 0);
    }

    // ---- caps ----

    /// Settle capture plus `periodic` 60 s ticks for the open event.
    async fn run_ticks(h: &Harness, periodic: usize) {
        h.advance(1_500).await;
        for _ in 0..periodic {
            h.advance(60_000).await;
        }
    }

    #[tokio::test]
    async fn per_event_cap_of_30_reports_cap_reached_once_and_stops() {
        let h = harness();
        h.focus(1).await;
        run_ticks(&h, 28).await;
        assert_eq!(h.frames().await.len(), 29);
        assert!(h.errors().await.is_empty());
        h.advance(60_000).await;
        assert_eq!(h.frames().await.len(), 30, "the 30th frame is kept");
        assert_eq!(
            h.errors().await,
            vec![(
                1,
                CaptureError::CapReached {
                    scope: CapScope::Event
                }
            )]
        );
        for _ in 0..5 {
            h.advance(60_000).await;
        }
        assert_eq!(h.capturer.calls(), 30, "no capture after the cap");
        assert_eq!(h.errors().await.len(), 1, "reported once");
        assert_eq!(h.timer.armed(), 0);
        // A new event starts its own count.
        h.focus(2).await;
        run_ticks(&h, 1).await;
        assert_eq!(h.capturer.calls(), 32);
        assert_eq!(h.shared.lock().await.policy.session_frames(), 32);
    }

    #[tokio::test]
    async fn per_session_cap_of_400_reports_cap_reached_once_and_stops() {
        let h = harness();
        // 13 events of 30 frames each: 390 frames.
        for id in 1..=13 {
            h.focus(id).await;
            run_ticks(&h, 29).await;
        }
        assert_eq!(h.frames().await.len(), 390);
        // Event 14 reaches the session cap at its 10th frame.
        h.focus(14).await;
        run_ticks(&h, 8).await;
        assert_eq!(h.frames().await.len(), 399);
        h.advance(60_000).await;
        assert_eq!(h.frames().await.len(), 400, "the 400th frame is kept");
        let session_cap = (
            14,
            CaptureError::CapReached {
                scope: CapScope::Session,
            },
        );
        assert_eq!(h.errors().await.last(), Some(&session_cap));
        for _ in 0..3 {
            h.advance(60_000).await;
        }
        // Later events are never captured and the cap is not reported again.
        h.focus(15).await;
        run_ticks(&h, 3).await;
        assert_eq!(h.capturer.calls(), 400);
        let errors = h.errors().await;
        let event_caps = errors
            .iter()
            .filter(|(_, e)| {
                *e == CaptureError::CapReached {
                    scope: CapScope::Event,
                }
            })
            .count();
        assert_eq!(event_caps, 13);
        assert_eq!(errors.iter().filter(|e| **e == session_cap).count(), 1);
        assert_eq!(errors.len(), 14);
        assert_eq!(h.timer.armed(), 0);
    }

    // ---- pause (D10) ----

    #[tokio::test]
    async fn paused_with_key_missing_never_calls_the_capturer() {
        let h = harness();
        h.shared.lock().await.policy.pause(PauseReason::KeyMissing);
        h.focus(1).await;
        run_ticks(&h, 3).await;
        assert_eq!(h.capturer.calls(), 0);
        assert!(h.frames().await.is_empty());
        // Events keep flowing while paused; a new focus is not captured either.
        h.focus(2).await;
        run_ticks(&h, 2).await;
        assert_eq!(h.capturer.calls(), 0);
        let st = h.shared.lock().await;
        assert!(st.policy.is_paused());
        assert_eq!(st.policy.pause_reasons(), vec![PauseReason::KeyMissing]);
    }

    #[tokio::test]
    async fn resume_with_a_different_reason_keeps_capture_paused() {
        let h = harness();
        h.shared.lock().await.policy.pause(PauseReason::KeyMissing);
        h.focus(1).await;
        h.shared
            .lock()
            .await
            .policy
            .resume(PauseReason::KeyRejected);
        run_ticks(&h, 2).await;
        assert_eq!(h.capturer.calls(), 0, "still paused for key_missing");
        {
            let mut st = h.shared.lock().await;
            assert_eq!(st.policy.pause_reasons(), vec![PauseReason::KeyMissing]);
            // Two reasons: clearing one leaves the other in force.
            st.policy.pause(PauseReason::SpendingCap);
            st.policy.resume(PauseReason::KeyMissing);
            assert_eq!(st.policy.pause_reasons(), vec![PauseReason::SpendingCap]);
        }
        h.advance(60_000).await;
        assert_eq!(h.capturer.calls(), 0, "still paused for spending_cap");
        h.shared
            .lock()
            .await
            .policy
            .resume(PauseReason::SpendingCap);
        assert_eq!(h.capturer.calls(), 0, "resume itself does not capture");
        h.advance(60_000).await;
        assert_eq!(h.capturer.calls(), 1, "capture runs once no reason is set");
        assert_eq!(h.frames().await.len(), 1);
    }

    #[tokio::test]
    async fn pause_during_an_in_flight_capture_drops_the_frame() {
        let hold = Arc::new(Semaphore::new(0));
        let h = harness_with(vec![plain(), stripes()], Some(hold.clone()));
        h.focus(1).await;
        h.advance(1_500).await;
        assert_eq!(h.capturer.calls(), 1, "capture in flight");
        h.shared
            .lock()
            .await
            .policy
            .pause(PauseReason::KeystoreLocked);
        hold.add_permits(1);
        run_ready().await;
        assert!(h.frames().await.is_empty(), "no frame kept while paused");
        h.shared
            .lock()
            .await
            .policy
            .resume(PauseReason::KeystoreLocked);
        hold.add_permits(1);
        h.advance(60_000).await;
        assert_eq!(h.frames().await.len(), 1, "the cadence survived the pause");
    }

    // ---- dedup ----

    #[tokio::test]
    async fn dedup_drops_a_frame_whose_hash_equals_the_previous_frame_of_the_event() {
        let (s, p) = (stripes(), plain());
        let h = harness_with(vec![s.clone(), s.clone(), s, p.clone(), p], None);
        h.focus(1).await;
        run_ticks(&h, 3).await;
        assert_eq!(h.capturer.calls(), 4);
        let frames = h.frames().await;
        assert_eq!(frames.len(), 2, "two equal frames were dropped");
        assert_ne!(frames[0].dhash, frames[1].dhash);
        assert_eq!(frames[1].jpeg, plain());
        assert_eq!(
            h.shared.lock().await.policy.session_frames(),
            2,
            "dropped frames do not count towards the caps"
        );
        // Dedup compares within one event: a new event's first frame is kept
        // even when it equals the previous event's last frame.
        h.focus(2).await;
        h.advance(1_500).await;
        let frames = h.frames().await;
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[2].event_id, 2);
        assert_eq!(frames[2].dhash, frames[1].dhash);
    }

    // ---- config, re-announce, capturer failure ----

    #[test]
    fn exact_defaults_and_the_period_is_clamped_to_30_to_300_seconds() {
        let c = CaptureConfig::default();
        assert_eq!(
            (c.settle_ms, c.period_ms, c.max_per_event, c.max_per_session),
            (1_500, 60_000, 30, 400)
        );
        assert_eq!(c.dedup_threshold, 0.05);
        assert_eq!(c.with_period_ms(10_000).period_ms, 30_000);
        assert_eq!(c.with_period_ms(45_000).period_ms, 45_000);
        assert_eq!(c.with_period_ms(900_000).period_ms, 300_000);
    }

    #[tokio::test]
    async fn reannounced_allow_for_the_open_event_keeps_its_timer() {
        let h = harness();
        let f = win("code", "main.rs", 1, h.now());
        h.focus_as(1, f.clone()).await;
        h.advance(1_000).await;
        // The shell re-announces the same window: same row, same Allow.
        h.focus_as(
            1,
            ShellFocus {
                ts_ms: h.now(),
                ..f
            },
        )
        .await;
        h.advance(500).await;
        assert_eq!(
            h.capturer.calls(),
            1,
            "settle measured from the first focus"
        );
        h.advance(60_000).await;
        assert_eq!(h.capturer.calls(), 2);
    }

    #[tokio::test]
    async fn capturer_failure_is_reported_and_the_cadence_continues() {
        struct Failing;
        impl Capturer for Failing {
            fn capture(&self) -> BoxFuture<'_, Result<CapturedImage, CaptureError>> {
                Box::pin(async { Err(CaptureError::Capture("no window".into())) })
            }
        }
        let h = harness();
        h.shared.lock().await.policy.capturer = Arc::new(Failing);
        h.focus(1).await;
        run_ticks(&h, 2).await;
        let errors = h.errors().await;
        assert_eq!(errors.len(), 3, "every tick still ran");
        assert_eq!(errors[0], (1, CaptureError::Capture("no window".into())));
        assert!(h.frames().await.is_empty());
        assert_eq!(h.timer.armed(), 1);
    }
}
