//! Session tests: a fake clock and timer drive every timer; the capturer,
//! batch sender, pass-2 client and key source are fakes. Nothing sleeps for
//! real.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex as StdMutex, OnceLock};

use chrono::Utc;
use image::{DynamicImage, Rgb, RgbImage};
use tokio::sync::Semaphore;

use super::*;
use crate::capture::CaptureError;
use crate::capture::frames::OutgoingBatch;
use crate::capture::policy::{CaptureTarget, CapturedImage, InlineBlocking};
use crate::events::browser::{BrowserEvent, BrowserKind};
use crate::llm::fake::FakeLlmClient;
use crate::llm::timeline::TimelineEntry;
use crate::llm::types::{LlmCompletion, LlmUsage};
use crate::llm::{BatchFailure, BatchOutcome, SummariseReport};
use crate::secret::Secret;
use crate::time::{FakeClock, FakeTimer};

mod browser_hiding;
mod e2e;
mod lifecycle;
mod pairing;
mod recovery;
mod regenerate;
mod spills;
mod state_machine;
mod stop;
mod wiring;

/// 2027-01-15 08:00:00 UTC.
const T0: Millis = 1_800_000_000_000;
const SEC: Millis = 1_000;
const MIN: Millis = 60_000;
/// The pass-1 task every successful fake batch reports.
const PASS1_TITLE: &str = "Wrote the session code";

fn encode(img: RgbImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
        .encode_image(&DynamicImage::ImageRgb8(img))
        .unwrap();
    bytes
}

/// A flat white frame.
fn plain() -> Vec<u8> {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES
        .get_or_init(|| encode(RgbImage::from_pixel(64, 64, Rgb([255, 255, 255]))))
        .clone()
}

/// Black stripes: far from `plain` in dHash, so dedup keeps both.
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

/// Alternates two clearly different frames; can fail, or hold every call
/// until the test adds a permit. It captures the target window unless
/// `focused` says another window has the focus by then.
struct FakeCapturer {
    clock: FakeClock,
    calls: AtomicUsize,
    fail: AtomicBool,
    hold: StdMutex<Option<Arc<Semaphore>>>,
    /// Every target asked for, in order.
    targets: StdMutex<Vec<CaptureTarget>>,
    /// `Some(id)`: the window the platform captures, whatever the target.
    focused: StdMutex<Option<Option<u64>>>,
}

impl FakeCapturer {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn targets(&self) -> Vec<CaptureTarget> {
        self.targets.lock().unwrap().clone()
    }

    /// Focus moves to `window` before the platform runs the capture.
    fn focus_moves_to(&self, window: Option<u64>) {
        *self.focused.lock().unwrap() = Some(window);
    }
}

impl Capturer for FakeCapturer {
    fn capture(&self, target: CaptureTarget) -> BoxFuture<'_, Result<CapturedImage, CaptureError>> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        let jpeg = if n.is_multiple_of(2) {
            plain()
        } else {
            stripes()
        };
        let at = self.clock.now_ms();
        let fail = self.fail.load(Ordering::SeqCst);
        let hold = self.hold.lock().unwrap().clone();
        let window_id = self.focused.lock().unwrap().unwrap_or(target.window_id);
        self.targets.lock().unwrap().push(target);
        Box::pin(async move {
            if let Some(h) = hold {
                h.acquire().await.unwrap().forget();
            }
            if fail {
                return Err(CaptureError::Capture("no window".into()));
            }
            Ok(CapturedImage {
                jpeg,
                captured_at_ms: at,
                window_id,
            })
        })
    }
}

/// Pass 1 stand-in: reports one task per batch, or fails when told to;
/// optionally holds every send until the test adds a permit.
#[derive(Default)]
struct FakeSender {
    /// Batch ids, in send order.
    sent: StdMutex<Vec<i64>>,
    /// Per-send failure flags, consumed in order; empty means succeed.
    failures: StdMutex<VecDeque<bool>>,
    /// The next send answers 401 (summarising stopped).
    stop_next: AtomicBool,
    hold: StdMutex<Option<Arc<Semaphore>>>,
}

impl FakeSender {
    fn sent(&self) -> Vec<i64> {
        self.sent.lock().unwrap().clone()
    }
}

impl BatchSender for FakeSender {
    fn send(&self, batch: OutgoingBatch) -> BoxFuture<'_, SummariseReport> {
        self.sent.lock().unwrap().push(batch.batch_id);
        let fail = self.failures.lock().unwrap().pop_front().unwrap_or(false);
        let stop = self.stop_next.swap(false, Ordering::SeqCst);
        let hold = self.hold.lock().unwrap().clone();
        let start = batch
            .frames
            .iter()
            .map(|f| f.captured_at_ms)
            .min()
            .unwrap_or(batch.batch_end_ms);
        let end = batch.batch_end_ms.max(start + MIN);
        Box::pin(async move {
            if let Some(h) = hold {
                h.acquire().await.unwrap().forget();
            }
            if stop {
                return SummariseReport {
                    result: Err(BatchFailure::Stopped(LlmError::Unauthorized)),
                    calls: Vec::new(),
                };
            }
            if fail {
                return SummariseReport {
                    result: Err(BatchFailure::Failed(LlmError::Timeout)),
                    calls: Vec::new(),
                };
            }
            SummariseReport {
                result: Ok(BatchOutcome {
                    entries: vec![TimelineEntry {
                        start_ms: start,
                        end_ms: end,
                        title: PASS1_TITLE.into(),
                        category: "Development".into(),
                        apps: vec!["code".into()],
                        details: Vec::new(),
                        confidence: Some(0.9),
                    }],
                    overview: None,
                    model: "m-pass1".into(),
                    usage: LlmUsage::default(),
                }),
                calls: Vec::new(),
            }
        })
    }
}

/// The keystore stand-in; optionally holds every call.
struct FakeKeys {
    available: AtomicBool,
    calls: AtomicUsize,
    hold: StdMutex<Option<Arc<Semaphore>>>,
}

impl FrameKeySource for FakeKeys {
    fn frame_key(&self) -> BoxFuture<'_, Option<FrameKey>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let hold = self.hold.lock().unwrap().clone();
        let available = self.available.load(Ordering::SeqCst);
        Box::pin(async move {
            if let Some(h) = hold {
                h.acquire().await.unwrap().forget();
            }
            available.then(|| FrameKey::from_secret(&Secret::new([7u8; 32])))
        })
    }
}

struct Harness {
    session: Arc<Session>,
    timer: FakeTimer,
    capturer: Arc<FakeCapturer>,
    sender: Arc<FakeSender>,
    keys: Arc<FakeKeys>,
}

fn harness() -> Harness {
    harness_with(Store::open_in_memory().unwrap(), |_| {})
}

/// A harness on `store` (launch recovery runs on it); `tweak` adjusts the
/// deps first.
fn harness_with(store: Store, tweak: impl FnOnce(&mut SessionDeps)) -> Harness {
    let clock = FakeClock::new(T0);
    let timer = FakeTimer::new(clock.clone());
    let capturer = Arc::new(FakeCapturer {
        clock: clock.clone(),
        calls: AtomicUsize::new(0),
        fail: AtomicBool::new(false),
        hold: StdMutex::new(None),
        targets: StdMutex::new(Vec::new()),
        focused: StdMutex::new(None),
    });
    let sender = Arc::new(FakeSender::default());
    let keys = Arc::new(FakeKeys {
        available: AtomicBool::new(true),
        calls: AtomicUsize::new(0),
        hold: StdMutex::new(None),
    });
    let mut deps = SessionDeps::new(
        Arc::new(clock),
        Arc::new(timer.clone()),
        capturer.clone(),
        sender.clone(),
        keys.clone(),
    );
    deps.blocking = Arc::new(InlineBlocking);
    tweak(&mut deps);
    Harness {
        session: Arc::new(Session::open(store, deps).unwrap()),
        timer,
        capturer,
        sender,
        keys,
    }
}

/// Lets every ready task run (current-thread runtime; no real waiting).
async fn run_ready() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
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

fn firefox(title: &str, id: u64, ts: Millis) -> ShellFocus {
    win("firefox", &format!("{title} — Mozilla Firefox"), id, ts)
}

/// Desktop/overview: nothing focused.
fn no_focus(ts: Millis) -> ShellFocus {
    ShellFocus {
        wm_class: None,
        title: None,
        window_id: None,
        hidden: false,
        hidden_reason: None,
        ts_ms: ts,
    }
}

fn browser_ev(kind: BrowserKind, title: &str, ts: Millis) -> BrowserEvent {
    BrowserEvent {
        profile: "Work".into(),
        browser: Some("firefox".into()),
        token_ok: true,
        kind,
        url: Some("https://example.test/doc?secret=1".into()),
        title: (kind == BrowserKind::Focus).then(|| title.to_string()),
        ts_ms: ts,
    }
}

fn day() -> DayRange {
    DayRange::in_zone(
        chrono::DateTime::from_timestamp_millis(T0)
            .unwrap()
            .date_naive(),
        &Utc,
    )
}

fn pass2(client: Arc<FakeLlmClient>) -> Pass2Deps {
    Pass2Deps {
        client,
        retry: RetryPolicy::default(),
        model: "m-pass2".into(),
        fallback_models: Vec::new(),
        never_include: Vec::new(),
        day: day(),
        cancel: CancelToken::new(),
        yesterday_override: None,
        sessions: None,
    }
}

/// The pass-2 input a request carried (its data block).
fn sent_input(request: &crate::llm::types::LlmRequest) -> crate::eod::pass2::Pass2Input {
    let text = &request.user_text;
    let start = text.find("<<<BEGIN UNTRUSTED DATA (JSON)>>>\n").unwrap();
    let block = &text[start..];
    let block =
        &block[block.find('\n').unwrap() + 1..block.find("\n<<<END UNTRUSTED DATA>>>").unwrap()];
    serde_json::from_str(block).unwrap()
}

const DRAFT_JSON: &str =
    r#"{"done":[{"text":"Shipped the session","projectId":null}],"inProgress":[],"upNext":[]}"#;

fn completion(content: &str) -> LlmCompletion {
    LlmCompletion {
        content: content.into(),
        model: "m-pass2-used".into(),
        usage: LlmUsage {
            prompt_tokens: 10,
            completion_tokens: 5,
            total_tokens: 15,
            cost_usd: Some(0.0001),
        },
    }
}

/// An event row as the tests read it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    id: i64,
    source: String,
    app_id: Option<String>,
    title: Option<String>,
    started_at: Millis,
    ended_at: Option<Millis>,
    hidden: bool,
    hidden_reason: Option<String>,
    afk: bool,
}

impl Harness {
    fn now(&self) -> Millis {
        self.timer.clock().now_ms()
    }

    /// Advances the fake clock (and every timer due) by `ms`.
    async fn advance(&self, ms: Millis) {
        run_ready().await;
        self.timer.advance_ms(ms);
        run_ready().await;
    }

    async fn focus(&self, f: ShellFocus) {
        self.session.on_focus(f).await.unwrap();
        run_ready().await;
    }

    async fn i64(&self, sql: &str) -> i64 {
        self.session
            .with_store(|s| s.conn().query_row(sql, [], |r| r.get(0)).unwrap())
            .await
    }

    async fn text(&self, sql: &str) -> Option<String> {
        self.session
            .with_store(|s| s.conn().query_row(sql, [], |r| r.get(0)).unwrap())
            .await
    }

    async fn rows(&self) -> Vec<Row> {
        self.session
            .with_store(|s| {
                let mut stmt = s
                    .conn()
                    .prepare(
                        "SELECT id, source, app_id, title, started_at, ended_at, hidden,
                                hidden_reason, afk
                         FROM events ORDER BY id",
                    )
                    .unwrap();
                stmt.query_map([], |r| {
                    Ok(Row {
                        id: r.get(0)?,
                        source: r.get(1)?,
                        app_id: r.get(2)?,
                        title: r.get(3)?,
                        started_at: r.get(4)?,
                        ended_at: r.get(5)?,
                        hidden: r.get(6)?,
                        hidden_reason: r.get(7)?,
                        afk: r.get(8)?,
                    })
                })
                .unwrap()
                .map(Result::unwrap)
                .collect()
            })
            .await
    }

    async fn shell_rows(&self) -> Vec<Row> {
        self.rows()
            .await
            .into_iter()
            .filter(|r| r.source == "shell")
            .collect()
    }

    /// `(state, pause_reason, ended_at)` of a `sessions` row.
    async fn session_row(&self, id: i64) -> (String, Option<String>, Option<Millis>) {
        self.session
            .with_store(|s| {
                s.conn()
                    .query_row(
                        "SELECT state, pause_reason, ended_at FROM sessions WHERE id = ?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .unwrap()
            })
            .await
    }

    async fn phase(&self) -> Phase {
        self.session.status().await.phase
    }

    /// The spec's privacy invariant query.
    async fn assert_privacy(&self) {
        assert_eq!(
            self.i64(
                "SELECT count(*) FROM events WHERE hidden = 1 AND (title IS NOT NULL OR url IS NOT NULL)"
            )
            .await,
            0,
            "privacy invariant"
        );
    }
}
