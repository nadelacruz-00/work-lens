//! Tests for the capture policy; see the parent module docs.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex as StdMutex, OnceLock};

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
/// until the test adds a permit to `hold`. It captures the target window
/// unless `focused` says another window has the focus by then.
struct FakeCapturer {
    clock: FakeClock,
    frames: Vec<Vec<u8>>,
    calls: AtomicUsize,
    hold: Option<Arc<Semaphore>>,
    /// Every target asked for, in order.
    targets: StdMutex<Vec<CaptureTarget>>,
    /// `Some(id)`: the window focused when the capture runs (the platform
    /// captures it, whatever the target). `None`: the target.
    focused: StdMutex<Option<Option<u64>>>,
}

impl FakeCapturer {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn targets(&self) -> Vec<CaptureTarget> {
        self.targets.lock().unwrap().clone()
    }

    /// Focus moves to `window` (the platform now captures that one).
    fn focus_moves_to(&self, window: Option<u64>) {
        *self.focused.lock().unwrap() = Some(window);
    }
}

impl Capturer for FakeCapturer {
    fn capture(&self, target: CaptureTarget) -> BoxFuture<'_, Result<CapturedImage, CaptureError>> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        let jpeg = self.frames[n % self.frames.len()].clone();
        let at = self.clock.now_ms();
        let hold = self.hold.clone();
        let window_id = self.focused.lock().unwrap().unwrap_or(target.window_id);
        self.targets.lock().unwrap().push(target);
        Box::pin(async move {
            if let Some(h) = hold {
                h.acquire().await.unwrap().forget();
            }
            Ok(CapturedImage {
                jpeg,
                captured_at_ms: at,
                window_id,
            })
        })
    }
}

#[derive(Default)]
struct RecordingSink {
    frames: Vec<Frame>,
    errors: Vec<(i64, CaptureError)>,
    /// Accepted frames, observable after the state is gone.
    accepted: Arc<AtomicUsize>,
}

impl FrameSink for RecordingSink {
    fn accept(&mut self, frame: Frame) {
        self.accepted.fetch_add(1, Ordering::SeqCst);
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
    harness_on(frames, hold, Arc::new(InlineBlocking))
}

fn harness_on(
    frames: Vec<Vec<u8>>,
    hold: Option<Arc<Semaphore>>,
    blocking: Arc<dyn BlockingExecutor>,
) -> Harness {
    let clock = FakeClock::new(T0);
    let timer = FakeTimer::new(clock.clone());
    let capturer = Arc::new(FakeCapturer {
        clock: clock.clone(),
        frames,
        calls: AtomicUsize::new(0),
        hold,
        targets: StdMutex::new(Vec::new()),
        focused: StdMutex::new(None),
    });
    let policy = CapturePolicy::new(
        CaptureConfig::default(),
        capturer.clone(),
        Arc::new(timer.clone()),
    )
    .with_blocking(blocking);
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
        browser: Some("firefox".into()),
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
        Begin::Capture {
            pause_epoch: 0,
            target: CaptureTarget {
                window_id: Some(1),
                wm_class: Some("code".into()),
            }
        }
    );
    st.policy.on_event_closed(1);
    let image = CapturedImage {
        jpeg: stripes(),
        captured_at_ms: T0,
        window_id: Some(1),
    };
    let hash = crate::capture::dhash::dhash_jpeg(&image.jpeg).unwrap();
    let keep_running = st.policy.finish_capture(
        token,
        Tick::Settle,
        0,
        Some(1),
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
        0,
        Some(1),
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
        fn capture(
            &self,
            _target: CaptureTarget,
        ) -> BoxFuture<'_, Result<CapturedImage, CaptureError>> {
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

/// Begin-side twin of the test above: a tick whose event closed (or was
/// replaced) before it got the lock stops without capturing.
#[tokio::test]
async fn tick_reaching_the_lock_after_its_event_closed_stops_before_capturing() {
    let h = harness();
    h.focus(1).await;
    let mut guard = h.shared.lock().await;
    let st = &mut *guard;
    let token = st.policy.open.as_ref().unwrap().token;
    st.policy.on_event_closed(1);
    assert_eq!(
        st.policy.begin_capture(token, Tick::Settle, &st.gate),
        Begin::Stop
    );
    drop(guard);
    // Another event is open and allowed now; the old token still stops.
    h.focus(2).await;
    let st = h.shared.lock().await;
    assert_eq!(
        st.policy.begin_capture(token, Tick::Settle, &st.gate),
        Begin::Stop
    );
    let current = st.policy.open.as_ref().unwrap().token;
    assert_eq!(
        st.policy.begin_capture(current, Tick::Settle, &st.gate),
        Begin::Capture {
            pause_epoch: 0,
            target: CaptureTarget {
                window_id: Some(2),
                wm_class: Some("code".into()),
            }
        }
    );
}

/// Without a tokio runtime `on_focus` cannot spawn its timer: it logs an
/// error and schedules nothing instead of panicking.
#[test]
fn on_focus_outside_a_runtime_schedules_nothing_and_does_not_panic() {
    let h = harness();
    let mut guard = h.shared.try_lock().unwrap();
    let st = &mut *guard;
    let d = st.gate.decide(&win("code", "a.rs", 1, T0), true);
    assert!(matches!(d, GateDecision::Allow { .. }));
    st.policy.on_focus(&h.shared, 1, d);
    assert_eq!(st.policy.open_event(), None);
    assert_eq!(h.timer.armed(), 0);
}

/// A pause that began and ended while the capture was in flight still
/// drops that frame: it may show what the pause was meant to protect.
#[tokio::test]
async fn pause_and_resume_during_an_in_flight_capture_drop_the_frame() {
    let hold = Arc::new(Semaphore::new(0));
    let h = harness_with(vec![plain(), stripes()], Some(hold.clone()));
    h.focus(1).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1, "capture in flight");
    {
        let mut st = h.shared.lock().await;
        st.policy.pause(PauseReason::KeyRejected);
        st.policy.resume(PauseReason::KeyRejected);
        assert!(!st.policy.is_paused());
    }
    hold.add_permits(1);
    run_ready().await;
    assert!(
        h.frames().await.is_empty(),
        "frame from across a pause dropped"
    );
    hold.add_permits(1);
    h.advance(60_000).await;
    assert_eq!(h.frames().await.len(), 1, "the next tick captures again");
}

/// The tick holds only a `Weak` to the state while the capture is in
/// flight: dropping the session frees the state at once and the frame that
/// comes back later is discarded.
#[tokio::test]
async fn dropping_the_session_during_a_held_capture_frees_the_state() {
    let hold = Arc::new(Semaphore::new(0));
    let h = harness_with(vec![plain(), stripes()], Some(hold.clone()));
    let accepted = h.shared.lock().await.sink.accepted.clone();
    h.focus(1).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1, "capture in flight");
    let Harness {
        shared,
        timer,
        capturer,
    } = h;
    let weak = Arc::downgrade(&shared);
    drop(shared);
    run_ready().await;
    assert!(
        weak.upgrade().is_none(),
        "the in-flight tick does not keep the session state alive"
    );
    hold.add_permits(1);
    run_ready().await;
    assert_eq!(timer.armed(), 0, "the timer ended with the session");
    timer.advance_ms(60_000);
    run_ready().await;
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        0,
        "the frame was discarded"
    );
    assert_eq!(capturer.calls(), 1);
    assert_eq!(timer.armed(), 0);
}

// ---- decode + dHash off the async workers (R18) ----

/// Counts jobs and runs them inline.
#[derive(Default)]
struct CountingBlocking(AtomicUsize);

impl BlockingExecutor for CountingBlocking {
    fn run(&self, job: HashJob) -> BoxFuture<'static, Hashed> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(job()))
    }
}

#[tokio::test]
async fn decode_and_dhash_run_through_the_blocking_executor() {
    let blocking = Arc::new(CountingBlocking::default());
    let h = harness_on(vec![plain(), stripes()], None, blocking.clone());
    h.focus(1).await;
    run_ticks(&h, 2).await;
    assert_eq!(h.capturer.calls(), 3);
    assert_eq!(blocking.0.load(Ordering::SeqCst), 3, "one job per capture");
    assert_eq!(h.frames().await.len(), 3);
}

#[tokio::test]
async fn tokio_blocking_turns_a_panicked_job_into_a_decode_error() {
    let out = TokioBlocking
        .run(Box::new(|| panic!("decoder blew up")))
        .await;
    assert!(matches!(out, Err(CaptureError::Decode(_))), "{out:?}");
    // A normal job returns its result.
    let image = CapturedImage {
        jpeg: stripes(),
        captured_at_ms: T0,
        window_id: Some(1),
    };
    let expected = crate::capture::dhash::dhash_jpeg(&image.jpeg).unwrap();
    let out = TokioBlocking
        .run(Box::new(move || Ok((image, expected))))
        .await
        .unwrap();
    assert_eq!(out.1, expected);
}

/// The production executor end to end. The blocking pool runs on its own
/// thread, so this test waits for the frame with a bounded real wait
/// (yielding, at most 5 s) instead of assuming an order.
#[tokio::test]
async fn default_executor_hashes_on_the_blocking_pool() {
    let h = harness_on(vec![plain(), stripes()], None, Arc::new(TokioBlocking));
    h.focus(1).await;
    h.advance(1_500).await;
    // A generous bound (no sleep): the job normally lands in microseconds,
    // but a loaded CI runner can delay the blocking pool.
    let arrived = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while h.frames().await.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(arrived.is_ok(), "frame hashed on the blocking pool");
    let frames = h.frames().await;
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0].dhash,
        crate::capture::dhash::dhash_jpeg(&plain()).unwrap()
    );
}

// ---- capture target (S4 final review I1) ----

#[tokio::test]
async fn the_capture_names_the_window_the_gate_approved() {
    let h = harness();
    h.focus(5).await;
    h.advance(1_500).await;
    assert_eq!(
        h.capturer.targets(),
        vec![CaptureTarget {
            window_id: Some(5),
            wm_class: Some("code".into()),
        }]
    );
    assert_eq!(h.frames().await.len(), 1, "the matching frame is kept");
}

/// Focus moved to a personal window between the gate check and the
/// platform's capture, and the focus change has not been routed yet: the
/// frame is of a window the gate never approved, so it is dropped (and the
/// gate is not told the approved window was captured).
#[tokio::test]
async fn a_frame_of_another_window_is_dropped() {
    let h = harness();
    h.browser_allowed(1).await;
    h.capturer.focus_moves_to(Some(99));
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
    assert!(h.frames().await.is_empty(), "frame of window 99 dropped");
    assert!(h.errors().await.is_empty(), "no notice for a raced focus");
    assert_eq!(h.shared.lock().await.policy.session_frames(), 0);
    // Not captured as far as the gate knows: the work blur still revokes.
    assert_eq!(
        h.gate_only(BrowserKind::Blur).await,
        Some(GateDecision::Deny {
            reason: crate::events::HiddenReason::NoWorkSignal
        })
    );
}

#[tokio::test]
async fn a_frame_without_a_window_id_is_dropped_when_the_event_has_one() {
    let h = harness();
    h.focus(1).await;
    h.capturer.focus_moves_to(None);
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
    assert!(h.frames().await.is_empty());
    // The cadence goes on; once the platform captures window 1 again the
    // frame is kept.
    h.capturer.focus_moves_to(Some(1));
    h.advance(60_000).await;
    assert_eq!(h.capturer.calls(), 2);
    assert_eq!(h.frames().await.len(), 1);
}

#[tokio::test]
async fn an_event_without_a_window_id_keeps_the_frame() {
    let h = harness();
    let f = ShellFocus {
        window_id: None,
        ..win("code", "main.rs", 0, h.now())
    };
    h.focus_as(1, f).await;
    h.capturer.focus_moves_to(Some(3));
    h.advance(1_500).await;
    assert_eq!(
        h.capturer.targets()[0],
        CaptureTarget {
            window_id: None,
            wm_class: Some("code".into()),
        }
    );
    assert_eq!(h.frames().await.len(), 1);
}

#[tokio::test]
async fn a_capture_refused_as_not_focused_is_skipped_without_a_notice() {
    struct Moved;
    impl Capturer for Moved {
        fn capture(
            &self,
            _target: CaptureTarget,
        ) -> BoxFuture<'_, Result<CapturedImage, CaptureError>> {
            Box::pin(async { Err(CaptureError::NotFocused) })
        }
    }
    let h = harness();
    h.shared.lock().await.policy.capturer = Arc::new(Moved);
    h.focus(1).await;
    run_ticks(&h, 1).await;
    assert!(h.errors().await.is_empty(), "{:?}", h.errors().await);
    assert!(h.frames().await.is_empty());
    assert_eq!(h.timer.armed(), 1, "the cadence goes on");
}
