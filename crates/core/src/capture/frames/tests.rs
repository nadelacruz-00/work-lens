//! Tests for the frame store; see the parent module docs.

use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::{MutexGuard, Semaphore};

use super::*;
use crate::capture::envelope;
use crate::llm::fake::FakeLlmClient;
use crate::llm::timeline::TimelineEntry;
use crate::llm::types::{LlmCompletion, LlmUsage};
use crate::llm::{BatchFailure, BatchOutcome, CallKind, LlmCallRecord, RecordingSleeper};
use crate::secret::Secret;
use crate::time::{FakeClock, FakeTimer};

const T0: Millis = 1_800_000_000_000;
const MIN: Millis = 60_000;

fn key() -> FrameKey {
    Secret::new([9u8; 32])
}

/// Distinct, recognisable bytes per frame.
fn jpeg(n: u64) -> Vec<u8> {
    format!("\u{FF}JPEG frame {n:04} ").into_bytes().repeat(8)
}

/// Session-shaped state: the store and the frame store behind one mutex.
struct State {
    store: Store,
    frames: FrameStore,
}

impl FrameHost for State {
    fn frame_parts(&mut self) -> FrameParts<'_> {
        FrameParts {
            frames: &mut self.frames,
            store: &self.store,
        }
    }
}

struct Harness {
    shared: Arc<Mutex<State>>,
    timer: FakeTimer,
    next_frame: AtomicU64,
}

async fn harness_with(
    config: FrameConfig,
    sender: Arc<dyn BatchSender>,
    key: Option<FrameKey>,
) -> Harness {
    harness_on(Store::open_in_memory().unwrap(), config, sender, key).await
}

async fn harness_on(
    store: Store,
    config: FrameConfig,
    sender: Arc<dyn BatchSender>,
    key: Option<FrameKey>,
) -> Harness {
    let clock = FakeClock::new(T0);
    let timer = FakeTimer::new(clock.clone());
    store
        .conn()
        .execute_batch(&format!(
            "INSERT INTO sessions(id, started_at, state) VALUES (1, {T0}, 'recording');
             INSERT INTO events(id, source, app_id, title, started_at)
               VALUES (1, 'shell', 'code', 'main.rs', {T0});"
        ))
        .unwrap();
    let mut frames = FrameStore::new(1, config, sender, Arc::new(clock), Arc::new(timer.clone()));
    frames.set_frame_key(key);
    let shared = Arc::new(Mutex::new(State { store, frames }));
    shared.lock().await.frames.attach(&shared);
    Harness {
        shared,
        timer,
        next_frame: AtomicU64::new(0),
    }
}

async fn harness(sender: Arc<dyn BatchSender>) -> Harness {
    harness_with(FrameConfig::default(), sender, Some(key())).await
}

/// Lets every ready task run (current-thread runtime; no real waiting).
async fn run_ready() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

impl Harness {
    async fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.lock().await
    }

    /// `n` frames through the capture policy's sink, one minute apart.
    async fn accept(&self, n: usize) {
        for _ in 0..n {
            {
                let mut guard = self.lock().await;
                let now = self.timer.clock().now_ms();
                let i = self.next_frame.fetch_add(1, Ordering::SeqCst);
                let mut sink = guard.frame_parts();
                FrameSink::accept(
                    &mut sink,
                    Frame {
                        event_id: 1,
                        jpeg: jpeg(i),
                        captured_at_ms: now,
                        dhash: i,
                    },
                );
            }
            run_ready().await;
            self.timer.advance_ms(MIN);
            run_ready().await;
        }
    }

    async fn i64(&self, sql: &str) -> i64 {
        self.lock()
            .await
            .store
            .conn()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    }

    /// `(state, has bytes)` of every frame row, by id.
    async fn frames(&self) -> Vec<(String, bool)> {
        let guard = self.lock().await;
        let mut stmt = guard
            .store
            .conn()
            .prepare("SELECT state, bytes_encrypted IS NOT NULL FROM frames ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    async fn batches(&self) -> Vec<String> {
        let guard = self.lock().await;
        let mut stmt = guard
            .store
            .conn()
            .prepare("SELECT state FROM batches ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    async fn pending_since(&self) -> Option<String> {
        let guard = self.lock().await;
        guard
            .store
            .conn()
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [PENDING_SINCE_KEY],
                |r| r.get(0),
            )
            .ok()
    }
}

fn states(frames: &[(String, bool)]) -> Vec<&str> {
    frames.iter().map(|(s, _)| s.as_str()).collect()
}

const GOOD6: &str = r#"{"overview":"Coded","tasks":[{"title":"Write code","category":"Development","fromFrame":0,"toFrame":5,"confidence":0.9}]}"#;

fn completion(content: &str) -> LlmCompletion {
    LlmCompletion {
        content: content.into(),
        model: "m-used".into(),
        usage: LlmUsage {
            prompt_tokens: 100,
            completion_tokens: 20,
            total_tokens: 120,
            cost_usd: Some(0.001),
        },
    }
}

fn summarise_sender(client: Arc<FakeLlmClient>) -> Arc<SummariseSender> {
    Arc::new(SummariseSender {
        client,
        clock: Arc::new(FakeClock::new(T0)),
        sleeper: Arc::new(RecordingSleeper::new()),
        policy: RetryPolicy::default(),
        model: "m-main".into(),
        fallback_models: vec![],
        never_include: vec![],
    })
}

#[tokio::test]
async fn six_frames_send_one_batch_and_drop_the_bytes() {
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(GOOD6)));
    let h = harness(summarise_sender(client.clone())).await;

    h.accept(5).await;
    assert!(client.requests().is_empty(), "5 frames do not send");
    assert_eq!(h.lock().await.frames.memory_frames(), 5);
    h.accept(1).await;

    let requests = client.requests();
    assert_eq!(requests.len(), 1, "the 6th frame sends one batch");
    assert_eq!(requests[0].images.len(), 6);
    assert_eq!(states(&h.frames().await), vec!["uploaded"; 6]);
    assert!(h.frames().await.iter().all(|(_, bytes)| !bytes));
    assert_eq!(
        h.i64("SELECT count(*) FROM frames WHERE uploaded_at IS NULL")
            .await,
        0
    );
    assert_eq!(h.batches().await, vec!["done"]);
    {
        let guard = h.lock().await;
        assert_eq!(guard.frames.memory_frames(), 0, "bytes dropped");
        assert_eq!(guard.frames.in_flight(), 0);
    }
    // R5: the attempt is recorded against the batch.
    assert_eq!(
        h.i64(
            "SELECT count(*) FROM llm_calls WHERE kind = 'pass1' AND status = 'ok' AND batch_id = 1"
        )
        .await,
        1
    );
    // R6: the merged timeline is the session's tasks.
    let tasks = crate::tasks::session_tasks(&h.lock().await.store, 1).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "Write code");
    assert_eq!(h.pending_since().await, None);
}

/// What a [`FakeSender`] got: `(batch_id, captured_at of each frame, jpeg
/// of each frame)`.
type Received = (i64, Vec<Millis>, Vec<Vec<u8>>);

/// Scripted sender: records each batch, optionally holds until the test
/// adds a permit, then replays the next scripted result (one call record
/// per send). An exhausted script fails the batch.
#[derive(Default)]
struct FakeSender {
    script: StdMutex<VecDeque<Result<BatchOutcome, BatchFailure>>>,
    received: StdMutex<Vec<Received>>,
    hold: Option<Arc<Semaphore>>,
}

impl FakeSender {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn held(hold: Arc<Semaphore>) -> Arc<Self> {
        Arc::new(Self {
            hold: Some(hold),
            ..Self::default()
        })
    }

    fn push(&self, result: Result<BatchOutcome, BatchFailure>) {
        self.script.lock().unwrap().push_back(result);
    }

    fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }
}

impl BatchSender for FakeSender {
    fn send(&self, batch: OutgoingBatch) -> BoxFuture<'_, SummariseReport> {
        self.received.lock().unwrap().push((
            batch.batch_id,
            batch.frames.iter().map(|f| f.captured_at_ms).collect(),
            batch.frames.iter().map(|f| f.jpeg.clone()).collect(),
        ));
        Box::pin(async move {
            if let Some(hold) = &self.hold {
                hold.acquire().await.unwrap().forget();
            }
            let result =
                self.script
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(Err(BatchFailure::Failed(LlmError::Network(
                        "unscripted".into(),
                    ))));
            let status = if result.is_ok() { "ok" } else { "server" };
            SummariseReport {
                result,
                calls: vec![LlmCallRecord {
                    kind: CallKind::Pass1,
                    batch_id: Some(batch.batch_id),
                    draft_id: None,
                    model: "m".into(),
                    prompt_tokens: 1,
                    completion_tokens: 1,
                    cost_usd: None,
                    status,
                    created_at: T0,
                }],
            }
        })
    }
}

fn entry(title: &str, start: Millis, end: Millis) -> TimelineEntry {
    TimelineEntry {
        start_ms: start,
        end_ms: end,
        title: title.into(),
        category: "Development".into(),
        apps: vec!["code".into()],
        details: vec![],
        confidence: Some(0.9),
    }
}

fn ok(title: &str) -> Result<BatchOutcome, BatchFailure> {
    Ok(BatchOutcome {
        entries: vec![entry(title, T0, T0 + 5 * MIN)],
        overview: None,
        model: "m".into(),
        usage: LlmUsage::default(),
    })
}

#[tokio::test]
async fn ten_minutes_after_the_first_frame_a_two_frame_batch_is_sent() {
    let sender = FakeSender::new();
    sender.push(ok("Read docs"));
    let h = harness(sender.clone()).await;
    h.accept(2).await; // frames at T0 and T0 + 1 min; the clock is now T0 + 2 min
    h.timer.advance_ms(8 * MIN - 1);
    run_ready().await;
    assert!(sender.received().is_empty(), "not before 10 min");
    h.timer.advance_ms(1);
    run_ready().await;
    let received = sender.received();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].1, vec![T0, T0 + MIN]);
    assert_eq!(h.batches().await, vec!["done"]);
    assert_eq!(states(&h.frames().await), vec!["uploaded"; 2]);
}

impl Harness {
    /// `(id, bytes_encrypted)` of every spilled frame, by id.
    async fn blobs(&self) -> Vec<(i64, Vec<u8>)> {
        let guard = self.lock().await;
        let mut stmt = guard
            .store
            .conn()
            .prepare("SELECT id, bytes_encrypted FROM frames WHERE state = 'spilled' ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

/// Privacy invariant: every spilled blob starts with the envelope header,
/// never equals (or contains) its plaintext, and opens back to it.
fn assert_envelopes(blobs: &[(i64, Vec<u8>)], plaintexts: &[Vec<u8>]) {
    assert_eq!(blobs.len(), plaintexts.len());
    for ((id, blob), plain) in blobs.iter().zip(plaintexts) {
        assert_eq!(&blob[..4], b"WLF1", "frame {id}");
        assert_eq!(
            blob.len(),
            envelope::HEADER_LEN + plain.len() + envelope::TAG_LEN
        );
        assert_ne!(blob, plain);
        assert!(!blob.windows(plain.len()).any(|w| w == plain.as_slice()));
        assert_eq!(&envelope::open(&key(), *id, blob).unwrap(), plain);
    }
}

#[tokio::test]
async fn three_failures_spill_the_batch_encrypted() {
    let client = Arc::new(FakeLlmClient::new());
    for _ in 0..3 {
        client.push_complete(Err(LlmError::Server(503)));
    }
    let h = harness(summarise_sender(client.clone())).await;
    h.accept(6).await;

    assert_eq!(client.requests().len(), 3, "S2 retried twice");
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(h.i64("SELECT attempts FROM batches").await, 3);
    assert_eq!(
        h.i64("SELECT count(*) FROM batches WHERE last_error IS NOT NULL")
            .await,
        1
    );
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE batch_id = 1 AND status = 'server'")
            .await,
        3
    );
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
    assert_envelopes(&h.blobs().await, &(0..6).map(jpeg).collect::<Vec<_>>());
    assert_eq!(
        h.i64("SELECT count(*) FROM frames WHERE spilled_at IS NULL")
            .await,
        0
    );
    let mut guard = h.lock().await;
    assert_eq!(guard.frames.memory_frames(), 0);
    assert_eq!(spilled_count(&guard.store).unwrap(), 6);
    assert_eq!(
        guard.frames.take_notices(),
        vec![FrameNotice::Spilled {
            batch_id: 1,
            frames: 6
        }]
    );
    drop(guard);
    assert_eq!(h.pending_since().await, None);
}

#[tokio::test]
async fn refusal_is_failed_permanent_and_its_frames_are_spilled() {
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Err(LlmError::Refusal));
    client.push_complete(Err(LlmError::Refusal));
    let h = harness(summarise_sender(client)).await;
    h.accept(6).await;
    assert_eq!(h.batches().await, vec!["failed_permanent"]);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
    assert_envelopes(&h.blobs().await, &(0..6).map(jpeg).collect::<Vec<_>>());
}

#[tokio::test]
async fn unauthorized_fails_the_batch_and_asks_the_session_to_stop_summarising() {
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Err(LlmError::Unauthorized));
    let h = harness(summarise_sender(client)).await;
    h.accept(6).await;
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
    assert_eq!(
        h.lock().await.frames.take_notices(),
        vec![
            FrameNotice::SummarisingStopped {
                batch_id: 1,
                error: LlmError::Unauthorized
            },
            FrameNotice::Spilled {
                batch_id: 1,
                frames: 6
            },
        ]
    );
}

#[tokio::test]
async fn without_a_frame_key_a_failed_batch_writes_no_bytes_and_reports_the_loss() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    let h = harness_with(FrameConfig::default(), sender, None).await;
    h.accept(6).await;
    // Privacy invariant: with the keystore unavailable no row holds bytes.
    assert_eq!(
        h.i64("SELECT count(*) FROM frames WHERE bytes_encrypted IS NOT NULL")
            .await,
        0
    );
    assert_eq!(states(&h.frames().await), vec!["purged"; 6]);
    assert_eq!(h.batches().await, vec!["failed"]);
    let mut guard = h.lock().await;
    assert_eq!(guard.frames.memory_frames(), 0);
    assert_eq!(
        guard.frames.take_notices(),
        vec![FrameNotice::FramesLost {
            batch_id: 1,
            frames: 6
        }]
    );
}

#[tokio::test]
async fn reaching_the_memory_cap_spills_the_oldest_unsent_frames() {
    let sender = FakeSender::new();
    let config = FrameConfig {
        memory_cap_frames: 3,
        ..FrameConfig::default()
    };
    let h = harness_with(config, sender.clone(), Some(key())).await;
    h.accept(4).await;
    assert!(
        sender.received().is_empty(),
        "the cap is a failure, not a send"
    );
    assert_eq!(
        states(&h.frames().await),
        vec!["spilled", "spilled", "spilled", "captured"]
    );
    assert_envelopes(&h.blobs().await, &(0..3).map(jpeg).collect::<Vec<_>>());
    assert_eq!(h.batches().await, vec!["failed", "open"]);
    assert_eq!(
        h.i64("SELECT count(*) FROM batches WHERE id = 1 AND last_error LIKE '%memory cap%'")
            .await,
        1
    );
    assert_eq!(h.lock().await.frames.memory_frames(), 1);
}

#[tokio::test]
async fn the_byte_cap_counts_the_bytes_held_in_memory() {
    let config = FrameConfig {
        memory_cap_bytes: 2 * jpeg(0).len() + 1,
        ..FrameConfig::default()
    };
    let h = harness_with(config, FakeSender::new(), Some(key())).await;
    h.accept(2).await;
    assert_eq!(states(&h.frames().await), vec!["captured"; 2]);
    h.accept(1).await;
    assert_eq!(states(&h.frames().await), vec!["spilled"; 3]);
    assert_eq!(h.lock().await.frames.memory_frames(), 0);
}

#[tokio::test]
async fn the_memory_cap_spills_an_older_in_flight_batch_first() {
    let hold = Arc::new(Semaphore::new(0));
    let sender = FakeSender::held(hold.clone());
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    let config = FrameConfig {
        memory_cap_frames: 8,
        ..FrameConfig::default()
    };
    let h = harness_with(config, sender.clone(), Some(key())).await;
    h.accept(8).await; // batch 1 (6 frames) in flight, batch 2 holds 2
    let mut want = vec!["spilled"; 6];
    want.extend(["captured"; 2]);
    assert_eq!(states(&h.frames().await), want);
    assert_eq!(h.batches().await, vec!["sending", "open"]);
    assert_eq!(h.lock().await.frames.memory_frames(), 2);
    hold.add_permits(1);
    run_ready().await;
    assert_eq!(h.batches().await, vec!["failed", "open"]);
    assert_eq!(states(&h.frames().await), want, "nothing spilled twice");
    assert_eq!(
        h.lock().await.frames.take_notices(),
        vec![FrameNotice::Spilled {
            batch_id: 1,
            frames: 6
        }]
    );
}

/// Six frames whose batch failed: spilled at the clock's time then.
async fn spilled_six(key: Option<FrameKey>) -> (Harness, Millis) {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    let h = harness_with(FrameConfig::default(), sender, key).await;
    h.accept(6).await;
    let spilled_at = h.i64("SELECT max(spilled_at) FROM frames").await;
    (h, spilled_at)
}

#[tokio::test]
async fn spilled_bytes_are_purged_after_24_hours() {
    let (h, spilled_at) = spilled_six(Some(key())).await;
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
    let now = h.timer.clock().now_ms();
    h.timer
        .advance_ms(spilled_at + SPILL_RETENTION_MS - 1 - now);
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.purge_expired(store).unwrap(), 0);
    }
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
    h.timer.advance_ms(1);
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.purge_expired(store).unwrap(), 6);
        assert_eq!(spilled_count(store).unwrap(), 0);
    }
    assert_eq!(h.frames().await, vec![("purged".to_string(), false); 6]);
}

#[tokio::test]
async fn discard_purges_every_spilled_frame_now() {
    let (h, _) = spilled_six(Some(key())).await;
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.discard_spilled(store).unwrap(), 6);
        assert_eq!(frames.discard_spilled(store).unwrap(), 0, "idempotent");
    }
    assert_eq!(h.frames().await, vec![("purged".to_string(), false); 6]);
}

#[tokio::test]
async fn exit_spills_every_frame_held_in_memory() {
    let hold = Arc::new(Semaphore::new(0));
    let h = harness_with(FrameConfig::default(), FakeSender::held(hold), Some(key())).await;
    h.accept(8).await; // batch 1 in flight (6 frames), batch 2 open (2)
    assert_eq!(h.pending_since().await, Some(T0.to_string()));
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.spill_all_on_exit(store).unwrap(), 8);
        assert_eq!(frames.memory_frames(), 0);
    }
    assert_eq!(states(&h.frames().await), vec!["spilled"; 8]);
    assert_envelopes(&h.blobs().await, &(0..8).map(jpeg).collect::<Vec<_>>());
    assert_eq!(h.batches().await, vec!["failed", "failed"]);
    assert_eq!(h.pending_since().await, None);
    run_ready().await;
    assert_eq!(h.timer.armed(), 0, "the open batch's window timer is gone");
}

#[tokio::test]
async fn a_crash_reports_the_range_of_frames_lost_from_memory_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("worklens.db");
    {
        let store = Store::open(&path).unwrap();
        let h = harness_on(
            store,
            FrameConfig::default(),
            FakeSender::new(),
            Some(key()),
        )
        .await;
        h.accept(3).await; // T0, T0 + 1 min, T0 + 2 min, all in memory
        assert_eq!(h.pending_since().await, Some(T0.to_string()));
        // The process dies: no spill, no send.
    }
    let store = Store::open(&path).unwrap();
    let lost = lost_frames_on_launch(&store).unwrap().unwrap();
    assert_eq!(
        lost,
        LostFrames {
            from_ms: T0,
            to_ms: T0 + 2 * MIN,
            frames: 3
        }
    );
    assert_eq!(
        lost.label(FixedOffset::east_opt(0).unwrap()),
        "08:00 - 08:02"
    );
    assert_eq!(
        lost.label(FixedOffset::east_opt(8 * 3600).unwrap()),
        "16:00 - 16:02"
    );
    let n = |sql: &str| -> i64 { store.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(n("SELECT count(*) FROM frames WHERE state = 'purged'"), 3);
    assert_eq!(
        n("SELECT count(*) FROM frames WHERE bytes_encrypted IS NOT NULL"),
        0
    );
    assert_eq!(n("SELECT count(*) FROM batches WHERE state = 'failed'"), 1);
    assert_eq!(n("SELECT count(*) FROM settings"), 0);
    assert_eq!(
        lost_frames_on_launch(&store).unwrap(),
        None,
        "reported once"
    );
}
