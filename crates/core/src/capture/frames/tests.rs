//! Tests for the frame store; see the parent module docs.

use std::collections::VecDeque;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::FixedOffset;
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
    FrameKey::from_secret(&Secret::new([9u8; 32]))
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
            "INSERT OR IGNORE INTO sessions(id, started_at, state) VALUES (1, {T0}, 'recording');
             INSERT OR IGNORE INTO events(id, source, app_id, title, started_at)
               VALUES (1, 'shell', 'code', 'main.rs', {T0}),
                      (2, 'shell', 'secret-app', 'Private', {T0});"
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
        self.accept_for(1, n).await;
    }

    /// `n` frames of `event_id`, one minute apart.
    async fn accept_for(&self, event_id: i64, n: usize) {
        for _ in 0..n {
            {
                let mut guard = self.lock().await;
                let now = self.timer.clock().now_ms();
                let i = self.next_frame.fetch_add(1, Ordering::SeqCst);
                let mut sink = guard.frame_parts();
                FrameSink::accept(
                    &mut sink,
                    Frame {
                        event_id,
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
    assert!(
        requests[0].user_text.contains("\"code\"") && requests[0].user_text.contains("main.rs"),
        "frames are annotated with their event's app and title"
    );
    assert_eq!(
        h.timer.armed(),
        0,
        "the count-sealed batch's window timer is gone"
    );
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
    /// The send of this batch panics.
    panic_on: Option<i64>,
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
            if self.panic_on == Some(batch.batch_id) {
                panic!("fake sender panicked on batch {}", batch.batch_id);
            }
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
    /// `(aad, bytes_encrypted)` of every spilled frame, by id.
    async fn blobs(&self) -> Vec<(envelope::FrameAad, Vec<u8>)> {
        let guard = self.lock().await;
        let mut stmt = guard
            .store
            .conn()
            .prepare(
                "SELECT id, event_id, captured_at, bytes_encrypted FROM frames
                 WHERE state = 'spilled' ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok((
                envelope::FrameAad {
                    frame_id: r.get(0)?,
                    event_id: r.get(1)?,
                    captured_at_ms: r.get(2)?,
                },
                r.get(3)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }
}

/// Privacy invariant: every spilled blob starts with the envelope header,
/// never equals (or contains) its plaintext, and opens back to it.
fn assert_envelopes(blobs: &[(envelope::FrameAad, Vec<u8>)], plaintexts: &[Vec<u8>]) {
    assert_eq!(blobs.len(), plaintexts.len());
    for ((aad, blob), plain) in blobs.iter().zip(plaintexts) {
        assert_eq!(&blob[..4], b"WLF1", "frame {}", aad.frame_id);
        assert_eq!(
            blob.len(),
            envelope::HEADER_LEN + plain.len() + envelope::TAG_LEN
        );
        assert_ne!(blob, plain);
        assert!(!blob.windows(plain.len()).any(|w| w == plain.as_slice()));
        assert_eq!(&envelope::open(&key(), aad, blob).unwrap(), plain);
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
            frames: 6,
            reason: LossReason::KeyUnavailable,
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

/// Ruling: the cap spills the oldest UNSENT frames only. An in-flight
/// batch's frames count towards the cap but are never spilled by it
/// (spilling them would free nothing: the upload holds its own copy).
#[tokio::test]
async fn the_memory_cap_never_spills_an_in_flight_batch() {
    let hold = Arc::new(Semaphore::new(0));
    let sender = FakeSender::held(hold.clone());
    sender.push(ok("Write code"));
    let config = FrameConfig {
        memory_cap_frames: 8,
        ..FrameConfig::default()
    };
    let h = harness_with(config, sender.clone(), Some(key())).await;
    h.accept(8).await; // batch 1 (6 frames) in flight, batch 2 holds 2: cap reached
    let mut want = vec!["captured"; 6];
    want.extend(["spilled"; 2]);
    assert_eq!(states(&h.frames().await), want);
    assert_eq!(h.batches().await, vec!["sending", "failed"]);
    assert_eq!(h.lock().await.frames.memory_frames(), 6);
    hold.add_permits(1);
    run_ready().await;
    assert_eq!(h.batches().await, vec!["done", "failed"]);
    let mut want = vec!["uploaded"; 6];
    want.extend(["spilled"; 2]);
    assert_eq!(states(&h.frames().await), want);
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
async fn counters_follow_spills_failures_and_discards() {
    // Counters are process-wide and other tests run alongside: only growth
    // is asserted.
    let before = crate::telemetry::counters().snapshot();
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    sender.push(Err(BatchFailure::Permanent(LlmError::Refusal)));
    let h = harness_with(FrameConfig::default(), sender, Some(key())).await;
    h.accept(12).await;
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.discard_batch(store, 1).unwrap(), 6);
    }
    let after = crate::telemetry::counters().snapshot();
    assert!(after.frames_spilled >= before.frames_spilled + 12);
    assert!(after.batches_failed > before.batches_failed);
    assert!(after.batches_permanent > before.batches_permanent);
    assert!(after.frames_purged >= before.frames_purged + 6);
}

#[tokio::test]
async fn discard_batch_purges_only_that_batches_spilled_frames() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    sender.push(Err(BatchFailure::Permanent(LlmError::Refusal)));
    let h = harness_with(FrameConfig::default(), sender, Some(key())).await;
    h.accept(12).await;
    assert_eq!(states(&h.frames().await), vec!["spilled"; 12]);
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.discard_batch(store, 1).unwrap(), 6);
        assert_eq!(frames.discard_batch(store, 1).unwrap(), 0, "idempotent");
        assert_eq!(frames.discard_batch(store, 99).unwrap(), 0, "unknown batch");
        assert_eq!(spilled_count(store).unwrap(), 6, "batch 2 keeps its frames");
    }
    let mut want = vec![("purged".to_string(), false); 6];
    want.extend(vec![("spilled".to_string(), true); 6]);
    assert_eq!(h.frames().await, want);
}

#[tokio::test]
async fn discard_batch_leaves_the_frames_of_a_send_in_flight() {
    let (h, _) = spilled_six(Some(key())).await;
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        // A Retry is sending batch 1 (its frames stay spilled until it lands).
        store
            .conn()
            .execute("UPDATE batches SET state = 'sending' WHERE id = 1", [])
            .unwrap();
        assert_eq!(
            frames.discard_batch(store, 1).unwrap(),
            0,
            "nothing discarded"
        );
        assert_eq!(spilled_count(store).unwrap(), 6);
    }
    assert_eq!(h.frames().await, vec![("spilled".to_string(), true); 6]);
}

#[tokio::test]
async fn retry_batch_sends_only_that_batch() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    sender.push(Err(BatchFailure::Permanent(LlmError::Refusal)));
    sender.push(ok("Retried second"));
    let h = harness_with(FrameConfig::default(), sender.clone(), Some(key())).await;
    h.accept(12).await;
    assert_eq!(h.batches().await, vec!["failed", "failed_permanent"]);
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.retry_batch(store, 99).unwrap(), 0, "unknown batch");
        assert_eq!(frames.retry_batch(store, 2).unwrap(), 1);
        assert_eq!(
            frames.retry_batch(store, 2).unwrap(),
            0,
            "already in flight or done"
        );
    }
    run_ready().await;
    let received = sender.received();
    assert_eq!(received.len(), 3, "only one batch was sent again");
    assert_eq!(received[2].0, 2);
    assert_eq!(h.batches().await, vec!["failed", "done"]);
    let mut want = vec![("spilled".to_string(), true); 6];
    want.extend(vec![("uploaded".to_string(), false); 6]);
    assert_eq!(h.frames().await, want);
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

impl Harness {
    /// Stop, step 1 (under the lock): send the open batch, close the queue.
    async fn close_queue(&self) {
        let mut guard = self.lock().await;
        let State { store, frames } = &mut *guard;
        frames.close_queue(store).unwrap();
    }

    /// Stop, step 2: await the uploads (60 s ceiling) on a task of its own.
    fn await_in_flight(&self) -> tokio::task::JoinHandle<Result<StopReport, StoreError>> {
        let shared = self.shared.clone();
        tokio::spawn(async move { FrameStore::await_in_flight(&shared, STOP_CEILING_MS).await })
    }
}

#[tokio::test]
async fn stop_waits_for_a_batch_that_resolves_after_stop_began() {
    let hold = Arc::new(Semaphore::new(0));
    let sender = FakeSender::held(hold.clone());
    sender.push(ok("First"));
    sender.push(ok("Second"));
    let h = harness_with(FrameConfig::default(), sender.clone(), Some(key())).await;
    h.accept(8).await; // batch 1 in flight, batch 2 open with 2 frames

    h.close_queue().await;
    run_ready().await;
    assert_eq!(
        sender.received().len(),
        2,
        "close sends the open batch last"
    );
    let stop = h.await_in_flight();
    run_ready().await;
    assert!(!stop.is_finished(), "pass 2 must wait for the uploads");

    hold.add_permits(2); // the fake LLM answers after Stop began
    run_ready().await;
    assert!(stop.is_finished());
    assert_eq!(stop.await.unwrap().unwrap(), StopReport { stragglers: 0 });
    assert_eq!(h.batches().await, vec!["done", "done"]);
    assert_eq!(states(&h.frames().await), vec!["uploaded"; 8]);
    assert_eq!(h.lock().await.frames.in_flight(), 0);

    // No new sends after Stop: a late frame is spilled, never sent.
    h.accept(1).await;
    h.timer.advance_ms(BATCH_WINDOW_MS as Millis);
    run_ready().await;
    assert_eq!(sender.received().len(), 2);
    assert_eq!(h.batches().await, vec!["done", "done", "failed"]);
    assert_eq!(states(&h.frames().await)[8], "spilled");
}

#[tokio::test]
async fn await_uploads_waits_without_closing_the_queue() {
    let hold = Arc::new(Semaphore::new(0));
    let sender = FakeSender::held(hold.clone());
    sender.push(ok("First"));
    sender.push(ok("Second"));
    let h = harness_with(FrameConfig::default(), sender.clone(), Some(key())).await;
    h.accept(6).await; // batch 1 in flight
    let shared = h.shared.clone();
    let wait =
        tokio::spawn(async move { FrameStore::await_uploads(&shared, STOP_CEILING_MS).await });
    run_ready().await;
    assert!(!wait.is_finished(), "waits for the upload");
    hold.add_permits(2);
    run_ready().await;
    assert_eq!(wait.await.unwrap().unwrap(), StopReport { stragglers: 0 });
    assert_eq!(h.batches().await, vec!["done"]);

    // The queue is still open: the next batch is sent, not spilled.
    h.accept(6).await;
    assert_eq!(sender.received().len(), 2);
    assert_eq!(h.batches().await, vec!["done", "done"]);
}

#[tokio::test]
async fn stop_marks_an_upload_still_running_at_60_seconds_failed_and_spills_it() {
    let hold = Arc::new(Semaphore::new(0));
    let sender = FakeSender::held(hold.clone());
    sender.push(ok("Late"));
    let h = harness_with(FrameConfig::default(), sender.clone(), Some(key())).await;
    h.accept(6).await;
    h.close_queue().await;
    let stop = h.await_in_flight();
    run_ready().await;
    h.timer.advance_ms(STOP_CEILING_MS as Millis - 1);
    run_ready().await;
    assert!(!stop.is_finished(), "not before the 60 s ceiling");
    h.timer.advance_ms(1);
    run_ready().await;
    assert!(stop.is_finished());
    assert_eq!(stop.await.unwrap().unwrap(), StopReport { stragglers: 1 });
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
    assert_envelopes(&h.blobs().await, &(0..6).map(jpeg).collect::<Vec<_>>());
    assert_eq!(h.lock().await.frames.in_flight(), 0);

    // The straggler's task was aborted: a late answer changes nothing.
    hold.add_permits(1);
    run_ready().await;
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
}

impl Harness {
    async fn uploaded_at(&self) -> Vec<Option<Millis>> {
        let guard = self.lock().await;
        let mut stmt = guard
            .store
            .conn()
            .prepare("SELECT uploaded_at FROM frames ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

fn ok_report(batch_id: i64) -> SummariseReport {
    SummariseReport {
        result: ok("Write code"),
        calls: vec![LlmCallRecord {
            kind: CallKind::Pass1,
            batch_id: Some(batch_id),
            draft_id: None,
            model: "m".into(),
            prompt_tokens: 1,
            completion_tokens: 1,
            cost_usd: None,
            status: "ok",
            created_at: T0,
        }],
    }
}

/// 4d, order 1: the upload succeeds, then a spill runs: the uploaded
/// frames are never spilled.
#[tokio::test]
async fn upload_success_then_spill_never_spills_an_uploaded_frame() {
    let hold = Arc::new(Semaphore::new(0));
    let sender = FakeSender::held(hold.clone());
    sender.push(ok("Write code"));
    let h = harness_with(FrameConfig::default(), sender, Some(key())).await;
    h.accept(6).await;
    hold.add_permits(1);
    run_ready().await;
    assert_eq!(states(&h.frames().await), vec!["uploaded"; 6]);
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.spill_all_on_exit(store).unwrap(), 0);
        // spill() itself skips a row already uploaded, even if handed its
        // bytes (a stale in-memory copy).
        let stale = MemFrame {
            id: 1,
            event_id: 1,
            captured_at_ms: T0,
            jpeg: jpeg(0),
        };
        assert_eq!(frames.spill(store, 1, vec![stale]).unwrap(), 0);
    }
    assert_eq!(h.frames().await, vec![("uploaded".to_string(), false); 6]);
    assert_eq!(h.batches().await, vec!["done"]);
}

/// 4d, order 2: the batch is spilled while its upload runs, then the
/// upload succeeds: the spilled frames become uploaded and their blobs are
/// deleted exactly once.
#[tokio::test]
async fn spill_then_upload_success_deletes_the_spilled_frames_exactly_once() {
    let hold = Arc::new(Semaphore::new(0));
    let sender = FakeSender::held(hold.clone());
    sender.push(ok("Write code"));
    let h = harness_with(FrameConfig::default(), sender, Some(key())).await;
    h.accept(6).await;
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.spill_all_on_exit(store).unwrap(), 6);
    }
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);

    hold.add_permits(1); // the upload succeeds after the spill
    run_ready().await;
    assert_eq!(h.frames().await, vec![("uploaded".to_string(), false); 6]);
    assert_eq!(h.batches().await, vec!["done"]);
    assert_eq!(h.lock().await.frames.in_flight(), 0);
    let first = h.uploaded_at().await;
    assert!(first.iter().all(Option::is_some));

    // Deleting again is a no-op: the same success applied twice changes
    // nothing and duplicates no task.
    h.timer.advance_ms(MIN);
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        frames.on_sent(store, 1, ok_report(1)).unwrap();
        assert_eq!(spilled_count(store).unwrap(), 0);
        assert_eq!(crate::tasks::session_tasks(store, 1).unwrap().len(), 1);
    }
    assert_eq!(h.uploaded_at().await, first);
    assert_eq!(h.frames().await, vec![("uploaded".to_string(), false); 6]);
}

#[tokio::test]
async fn retry_sends_spilled_frames_from_their_blobs_and_never_reloads_memory() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    sender.push(Err(BatchFailure::Permanent(LlmError::Refusal)));
    sender.push(ok("Retried"));
    sender.push(ok("Retried permanent"));
    let h = harness_with(FrameConfig::default(), sender.clone(), Some(key())).await;
    h.accept(12).await;
    assert_eq!(h.batches().await, vec!["failed", "failed_permanent"]);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 12]);

    let retried = {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        let n = frames.retry_spilled(store, RetryScope::Failed).unwrap();
        assert_eq!(
            frames.memory_frames(),
            0,
            "spilled frames never re-enter the memory cap"
        );
        n
    };
    assert_eq!(retried, 1, "a failed_permanent batch waits for the user");
    run_ready().await;
    let received = sender.received();
    assert_eq!(received.len(), 3);
    assert_eq!(received[2].0, 1);
    assert_eq!(received[2].2, (0..6).map(jpeg).collect::<Vec<_>>());
    assert_eq!(received[2].1, received[0].1, "the original capture times");
    assert_eq!(h.batches().await, vec!["done", "failed_permanent"]);
    let mut want = vec![("uploaded".to_string(), false); 6];
    want.extend(vec![("spilled".to_string(), true); 6]);
    assert_eq!(h.frames().await, want);

    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 0);
        assert_eq!(
            frames
                .retry_spilled(store, RetryScope::FailedAndPermanent)
                .unwrap(),
            1
        );
    }
    run_ready().await;
    assert_eq!(h.batches().await, vec!["done", "done"]);
    assert_eq!(h.frames().await, vec![("uploaded".to_string(), false); 12]);
    let titles: Vec<String> = crate::tasks::session_tasks(&h.lock().await.store, 1)
        .unwrap()
        .into_iter()
        .map(|t| t.title)
        .collect();
    assert_eq!(titles, vec!["Retried", "Retried permanent"]);
}

#[tokio::test]
async fn retry_without_a_frame_key_sends_nothing() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    let h = harness_with(FrameConfig::default(), sender.clone(), Some(key())).await;
    h.accept(6).await;
    let mut guard = h.lock().await;
    let State { store, frames } = &mut *guard;
    frames.set_frame_key(None);
    assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 0);
    drop(guard);
    run_ready().await;
    assert_eq!(sender.received().len(), 1);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
}

impl Harness {
    /// One frame of `event_id` with these bytes and dHash, through the sink.
    async fn accept_frame(&self, jpeg: Vec<u8>, dhash: u64) {
        {
            let mut guard = self.lock().await;
            let now = self.timer.clock().now_ms();
            let mut sink = guard.frame_parts();
            FrameSink::accept(
                &mut sink,
                Frame {
                    event_id: 1,
                    jpeg,
                    captured_at_ms: now,
                    dhash,
                },
            );
        }
        run_ready().await;
    }
}

#[tokio::test]
async fn dhash_round_trips_the_u64_bit_pattern_through_sqlite() {
    let h = harness(FakeSender::new()).await;
    let hashes = [0, 1, 1 << 63, u64::MAX, 0x8000_0000_0000_0001];
    for d in hashes {
        h.accept_frame(jpeg(d), d).await;
    }
    let guard = h.lock().await;
    let stored: Vec<i64> = guard
        .store
        .conn()
        .prepare("SELECT dhash FROM frames ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(stored[3], -1, "u64::MAX is stored as the i64 bit pattern");
    let back: Vec<u64> = stored.into_iter().map(dhash_from_sql).collect();
    assert_eq!(back, hashes);
    assert_eq!(dhash_to_sql(1 << 63), i64::MIN);
}

#[tokio::test]
async fn a_frame_without_bytes_fails_the_batch_permanently_before_any_call() {
    let client = Arc::new(FakeLlmClient::new());
    let h = harness(summarise_sender(client.clone())).await;
    h.accept(5).await;
    h.accept_frame(Vec::new(), 99).await;
    assert!(client.requests().is_empty());
    assert_eq!(h.batches().await, vec!["failed_permanent"]);
    assert_eq!(
        h.i64("SELECT count(*) FROM batches WHERE last_error LIKE '%no image data%'")
            .await,
        1
    );
}

#[tokio::test]
async fn capture_errors_reach_the_session_as_notices() {
    let h = harness(FakeSender::new()).await;
    let mut guard = h.lock().await;
    let mut sink = guard.frame_parts();
    let cap = CaptureError::CapReached {
        scope: crate::capture::CapScope::Event,
    };
    FrameSink::capture_error(&mut sink, 4, &cap);
    assert_eq!(
        guard.frames.take_notices(),
        vec![FrameNotice::Capture {
            event_id: 4,
            error: cap
        }]
    );
}

#[tokio::test]
async fn a_store_never_attached_spills_instead_of_losing_the_batch() {
    let store = Store::open_in_memory().unwrap();
    store
        .conn()
        .execute_batch(&format!(
            "INSERT INTO sessions(id, started_at, state) VALUES (1, {T0}, 'recording');
             INSERT INTO events(id, source, app_id, started_at) VALUES (1, 'shell', 'code', {T0});"
        ))
        .unwrap();
    let clock = FakeClock::new(T0);
    let sender = FakeSender::new();
    let mut frames = FrameStore::new(
        1,
        FrameConfig {
            batch_frames: 1,
            ..FrameConfig::default()
        },
        sender.clone(),
        Arc::new(clock.clone()),
        Arc::new(FakeTimer::new(clock)),
    );
    frames.set_frame_key(Some(key()));
    let frame = Frame {
        event_id: 1,
        jpeg: jpeg(0),
        captured_at_ms: T0,
        dhash: 0,
    };
    frames.accept(&store, frame).unwrap();
    run_ready().await;
    assert!(sender.received().is_empty());
    let state: String = store
        .conn()
        .query_row("SELECT state FROM frames", [], |r| r.get(0))
        .unwrap();
    assert_eq!(state, "spilled");
}

#[test]
fn a_leftover_pending_since_without_lost_rows_reports_nothing() {
    let store = Store::open_in_memory().unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO settings(key, value) VALUES (?1, '1800000000000')",
            [PENDING_SINCE_KEY],
        )
        .unwrap();
    assert_eq!(lost_frames_on_launch(&store).unwrap(), None);
    let left: i64 = store
        .conn()
        .query_row("SELECT count(*) FROM settings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0, "the stale setting is cleared");
}

#[test]
fn defaults_are_the_spec_values() {
    assert_eq!(
        FrameConfig::default(),
        FrameConfig {
            batch_frames: 6,
            batch_window_ms: 600_000,
            memory_cap_frames: 300,
            memory_cap_bytes: 96 * 1024 * 1024,
            spill_retention_ms: 86_400_000,
        }
    );
    assert_eq!(STOP_CEILING_MS, 60_000);
}

impl Harness {
    /// Makes every later write matching `when` (an SQLite trigger) fail.
    async fn fail_writes(&self, table_event: &str, when: &str) {
        self.lock()
            .await
            .store
            .conn()
            .execute_batch(&format!(
                "CREATE TRIGGER forced_failure BEFORE {table_event} WHEN {when}
                 BEGIN SELECT RAISE(ABORT, 'forced failure'); END;"
            ))
            .unwrap();
    }

    /// A real SQLITE_FULL for the next write matching `table_event`/`when`:
    /// the page budget is the current size plus one and the trigger tries to
    /// grow the file by a megabyte.
    async fn fill_disk(&self, table_event: &str, when: &str) {
        let guard = self.lock().await;
        let conn = guard.store.conn();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS filler(b BLOB);")
            .unwrap();
        let pages: i64 = conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .unwrap();
        conn.query_row(
            &format!("PRAGMA max_page_count = {}", pages + 1),
            [],
            |_| Ok(()),
        )
        .unwrap();
        conn.execute_batch(&format!(
            "CREATE TRIGGER full_disk BEFORE {table_event} WHEN {when}
             BEGIN INSERT INTO filler VALUES (zeroblob(1000000)); END;"
        ))
        .unwrap();
    }

    async fn heal_disk(&self) {
        self.lock()
            .await
            .store
            .conn()
            .execute_batch("DROP TRIGGER full_disk;")
            .unwrap();
    }

    fn disk_fulls(notices: &[FrameNotice]) -> usize {
        notices
            .iter()
            .filter(|n| matches!(n, FrameNotice::DiskFull))
            .count()
    }

    fn batch_errors(notices: &[FrameNotice]) -> Vec<i64> {
        notices
            .iter()
            .filter_map(|n| match n {
                FrameNotice::BatchError { batch_id, .. } => Some(*batch_id),
                _ => None,
            })
            .collect()
    }
}

/// R19: a success is stored in one transaction (frames, batch, tasks); a
/// task write that fails leaves nothing half-done, and the frames are
/// spilled rather than dropped.
#[tokio::test]
async fn a_failed_task_write_rolls_back_the_success_and_spills_the_frames() {
    let sender = FakeSender::new();
    sender.push(ok("Write code"));
    let h = harness(sender).await;
    h.fail_writes("INSERT ON tasks", "1").await;
    h.accept(6).await;
    assert_eq!(h.batches().await, vec!["failed"], "not done");
    assert_eq!(
        states(&h.frames().await),
        vec!["spilled"; 6],
        "not uploaded"
    );
    assert_eq!(h.i64("SELECT count(*) FROM tasks").await, 0);
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE batch_id = 1")
            .await,
        1,
        "the spent call is recorded first, in its own transaction"
    );
    let notices = h.lock().await.frames.take_notices();
    assert_eq!(Harness::batch_errors(&notices), vec![1]);
}

/// A retry from spilled blobs is in flight when the app dies: at the next
/// launch its batch must not stay `sending` (retry would skip it forever).
#[tokio::test]
async fn launch_recovery_resets_a_batch_whose_retry_was_in_flight_at_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("worklens.db");
    {
        let hold = Arc::new(Semaphore::new(1)); // the first send answers
        let sender = FakeSender::held(hold);
        sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
        let h = harness_on(
            Store::open(&path).unwrap(),
            FrameConfig::default(),
            sender,
            Some(key()),
        )
        .await;
        h.accept(6).await;
        assert_eq!(h.batches().await, vec!["failed"]);
        {
            let mut guard = h.lock().await;
            let State { store, frames } = &mut *guard;
            assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 1);
        }
        run_ready().await;
        assert_eq!(h.batches().await, vec!["sending"]);
        // The process dies with the retry in flight: no exit spill.
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(
        lost_frames_on_launch(&store).unwrap(),
        None,
        "nothing was only in memory"
    );
    let state: String = store
        .conn()
        .query_row("SELECT state FROM batches", [], |r| r.get(0))
        .unwrap();
    assert_eq!(state, "failed");

    let sender = FakeSender::new();
    sender.push(ok("Recovered"));
    let h = harness_on(store, FrameConfig::default(), sender.clone(), Some(key())).await;
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 1);
    }
    run_ready().await;
    assert_eq!(sender.received().len(), 1);
    assert_eq!(h.batches().await, vec!["done"]);
    assert_eq!(states(&h.frames().await), vec!["uploaded"; 6]);
}

#[tokio::test]
async fn an_envelope_that_no_longer_opens_is_purged_and_reported_as_unreadable() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    let h = harness_with(FrameConfig::default(), sender.clone(), Some(key())).await;
    h.accept(6).await;
    let mut guard = h.lock().await;
    let State { store, frames } = &mut *guard;
    frames.take_notices();
    // The keystore was reset: a different key.
    frames.set_frame_key(Some(FrameKey::from_secret(&Secret::new([7u8; 32]))));
    assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 0);
    assert_eq!(
        frames.take_notices(),
        vec![FrameNotice::FramesLost {
            batch_id: 1,
            frames: 6,
            reason: LossReason::UnreadableEnvelope,
        }]
    );
    drop(guard);
    assert_eq!(h.frames().await, vec![("purged".to_string(), false); 6]);
    assert_eq!(sender.received().len(), 1, "nothing was sent again");
}

/// Privacy invariant on every spill path: without a frame key no row
/// gets bytes, and the loss is reported as KeyUnavailable.
async fn assert_lost_without_bytes(h: &Harness, batch_id: i64, frames: usize) {
    assert_eq!(
        h.i64("SELECT count(*) FROM frames WHERE bytes_encrypted IS NOT NULL")
            .await,
        0
    );
    let lost: Vec<FrameNotice> = h
        .lock()
        .await
        .frames
        .take_notices()
        .into_iter()
        .filter(|n| matches!(n, FrameNotice::FramesLost { .. }))
        .collect();
    assert_eq!(
        lost,
        vec![FrameNotice::FramesLost {
            batch_id,
            frames,
            reason: LossReason::KeyUnavailable,
        }]
    );
}

#[tokio::test]
async fn without_a_frame_key_the_memory_cap_writes_no_bytes() {
    let config = FrameConfig {
        memory_cap_frames: 3,
        ..FrameConfig::default()
    };
    let h = harness_with(config, FakeSender::new(), None).await;
    h.accept(3).await;
    assert_eq!(states(&h.frames().await), vec!["purged"; 3]);
    assert_lost_without_bytes(&h, 1, 3).await;
}

#[tokio::test]
async fn without_a_frame_key_the_exit_spill_writes_no_bytes() {
    let h = harness_with(FrameConfig::default(), FakeSender::new(), None).await;
    h.accept(2).await;
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.spill_all_on_exit(store).unwrap(), 0);
    }
    assert_eq!(states(&h.frames().await), vec!["purged"; 2]);
    assert_lost_without_bytes(&h, 1, 2).await;
}

#[tokio::test]
async fn without_a_frame_key_a_stop_straggler_writes_no_bytes() {
    let hold = Arc::new(Semaphore::new(0));
    let h = harness_with(FrameConfig::default(), FakeSender::held(hold), None).await;
    h.accept(6).await;
    h.close_queue().await;
    let stop = h.await_in_flight();
    run_ready().await;
    h.timer.advance_ms(STOP_CEILING_MS as Millis);
    run_ready().await;
    assert_eq!(stop.await.unwrap().unwrap(), StopReport { stragglers: 1 });
    assert_eq!(states(&h.frames().await), vec!["purged"; 6]);
    assert_lost_without_bytes(&h, 1, 6).await;
}

impl Harness {
    /// A task row of session 1 whose JSON is corrupt: building any batch
    /// context of the session (previous titles) fails.
    async fn corrupt_session_tasks(&self) {
        self.lock()
            .await
            .store
            .conn()
            .execute(
                "INSERT INTO tasks(session_id, started_at, ended_at, title, apps) VALUES (1, 0, 1, 't', 'not json')",
                [],
            )
            .unwrap();
    }
}

#[tokio::test]
async fn a_batch_that_cannot_be_marked_sending_is_failed_and_spilled_not_dropped() {
    let sender = FakeSender::new();
    let h = harness(sender.clone()).await;
    h.fail_writes("UPDATE ON batches", "NEW.state = 'sending'")
        .await;
    h.accept(6).await;
    assert!(sender.received().is_empty());
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
    assert_envelopes(&h.blobs().await, &(0..6).map(jpeg).collect::<Vec<_>>());
    let notices = h.lock().await.frames.take_notices();
    assert_eq!(Harness::batch_errors(&notices), vec![1]);
}

#[tokio::test]
async fn a_batch_whose_request_cannot_be_built_is_never_marked_sending() {
    let sender = FakeSender::new();
    let h = harness(sender.clone()).await;
    h.corrupt_session_tasks().await;
    h.accept(6).await;
    assert!(sender.received().is_empty());
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
    let notices = h.lock().await.frames.take_notices();
    assert_eq!(Harness::batch_errors(&notices), vec![1]);
}

#[tokio::test]
async fn a_retry_that_cannot_be_built_leaves_the_batch_failed_and_its_frames_spilled() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    let h = harness(sender.clone()).await;
    h.accept(6).await;
    h.corrupt_session_tasks().await;
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        frames.take_notices();
        assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 0);
        assert_eq!(Harness::batch_errors(&frames.take_notices()), vec![1]);
    }
    run_ready().await;
    assert_eq!(sender.received().len(), 1, "not sent again");
    assert_eq!(h.batches().await, vec!["failed"], "never left sending");
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
}

#[tokio::test]
async fn a_retry_that_cannot_be_marked_sending_is_reported_and_kept_spilled() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    let h = harness(sender.clone()).await;
    h.accept(6).await;
    h.fail_writes("UPDATE ON batches", "NEW.state = 'sending'")
        .await;
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        frames.take_notices();
        assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 0);
        assert_eq!(Harness::batch_errors(&frames.take_notices()), vec![1]);
    }
    run_ready().await;
    assert_eq!(sender.received().len(), 1);
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
}

fn panicking_on(batch_id: i64) -> Arc<FakeSender> {
    Arc::new(FakeSender {
        panic_on: Some(batch_id),
        ..FakeSender::default()
    })
}

#[tokio::test]
async fn a_panicked_upload_is_reaped_at_the_next_send_and_its_batch_spilled() {
    let sender = panicking_on(1);
    sender.push(ok("Second"));
    let h = harness(sender.clone()).await;
    h.accept(6).await; // batch 1's upload panics
    assert_eq!(h.batches().await, vec!["sending"]);
    h.accept(6).await; // dispatching batch 2 reaps batch 1
    assert_eq!(h.batches().await, vec!["failed", "done"]);
    let mut want = vec!["spilled"; 6];
    want.extend(["uploaded"; 6]);
    assert_eq!(states(&h.frames().await), want);
    let mut guard = h.lock().await;
    assert_eq!(guard.frames.in_flight(), 0);
    assert_eq!(Harness::batch_errors(&guard.frames.take_notices()), vec![1]);
}

#[tokio::test]
async fn stop_reaps_a_panicked_upload_as_failed_not_as_a_straggler() {
    let h = harness(panicking_on(1)).await;
    h.accept(6).await;
    h.close_queue().await;
    let stop = h.await_in_flight();
    run_ready().await;
    assert!(stop.is_finished(), "a panicked upload does not hold Stop");
    assert_eq!(stop.await.unwrap().unwrap(), StopReport { stragglers: 0 });
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(states(&h.frames().await), vec!["spilled"; 6]);
    assert_eq!(
        Harness::batch_errors(&h.lock().await.frames.take_notices()),
        vec![1]
    );
}

impl Harness {
    async fn discard_events(&self, events: &[i64]) -> usize {
        let mut guard = self.lock().await;
        let State { store, frames } = &mut *guard;
        frames.discard_event_frames(store, events).unwrap()
    }

    /// `(state, has bytes)` of the frames of `event_id`, by id.
    async fn event_frames(&self, event_id: i64) -> Vec<(String, bool)> {
        let guard = self.lock().await;
        let mut stmt = guard
            .store
            .conn()
            .prepare(
                "SELECT state, bytes_encrypted IS NOT NULL FROM frames WHERE event_id = ?1 ORDER BY id",
            )
            .unwrap();
        stmt.query_map([event_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

/// R20: hiding an app after the fact drops its unsent frames and purges
/// its spilled bytes; an upload already in flight is left alone.
#[tokio::test]
async fn discarding_an_events_frames_drops_unsent_and_spilled_ones_but_not_in_flight() {
    let hold = Arc::new(Semaphore::new(1)); // batch 1 answers at once
    let sender = FakeSender::held(hold.clone());
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    sender.push(ok("Second"));
    sender.push(ok("Third"));
    let h = harness(sender.clone()).await;
    h.accept_for(2, 6).await; // batch 1 fails: frames 1-6 spilled
    h.accept_for(2, 6).await; // batch 2 in flight: frames 7-12
    h.accept_for(1, 1).await; // open batch 3: 13 (event 1),
    h.accept_for(2, 2).await; //   14, 15 (event 2),
    h.accept_for(1, 1).await; //   16 (event 1)
    assert_eq!(h.batches().await, vec!["failed", "sending", "open"]);

    assert_eq!(h.discard_events(&[2]).await, 8, "6 spilled + 2 unsent");
    let mut want = vec![("purged".to_string(), false); 6];
    want.extend(vec![("captured".to_string(), false); 6]);
    want.extend(vec![("purged".to_string(), false); 2]);
    assert_eq!(h.event_frames(2).await, want);
    assert_eq!(
        h.event_frames(1).await,
        vec![("captured".to_string(), false); 2]
    );
    assert_eq!(h.lock().await.frames.memory_frames(), 6 + 2);
    assert_eq!(h.discard_events(&[2]).await, 0, "idempotent");

    hold.add_permits(2);
    run_ready().await; // batch 2 completes untouched
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        frames.flush(store).unwrap();
    }
    run_ready().await;
    let received = sender.received();
    assert_eq!(received.len(), 3);
    assert_eq!(
        received[2].2,
        vec![jpeg(12), jpeg(15)],
        "only event 1's frames"
    );
    assert_eq!(h.batches().await, vec!["failed", "done", "done"]);
    let mut want = vec![("purged".to_string(), false); 6];
    want.extend(vec![("uploaded".to_string(), false); 6]);
    want.extend(vec![("purged".to_string(), false); 2]);
    assert_eq!(h.event_frames(2).await, want);
    let mut guard = h.lock().await;
    let State { store, frames } = &mut *guard;
    assert_eq!(
        frames
            .retry_spilled(store, RetryScope::FailedAndPermanent)
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn discarding_every_frame_of_the_open_batch_closes_it() {
    let sender = FakeSender::new();
    sender.push(ok("Later"));
    let h = harness(sender.clone()).await;
    h.accept_for(2, 2).await;
    assert_eq!(h.discard_events(&[2]).await, 2);
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(h.lock().await.frames.memory_frames(), 0);
    assert_eq!(h.pending_since().await, None);
    run_ready().await;
    assert_eq!(h.timer.armed(), 0, "its window timer is gone");
    h.timer.advance_ms(BATCH_WINDOW_MS as Millis);
    run_ready().await;
    assert!(sender.received().is_empty(), "nothing sent for it");
    h.accept_for(1, 1).await;
    assert_eq!(h.batches().await, vec!["failed", "open"]);
}

/// R20 follow-up: a discarded event's frames still in an upload when it
/// fails are purged, not spilled, and no retry sends them.
#[tokio::test]
async fn frames_of_a_discarded_event_in_a_failing_upload_are_purged_not_spilled() {
    let hold = Arc::new(Semaphore::new(0));
    let sender = FakeSender::held(hold.clone());
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    sender.push(ok("Retried"));
    let h = harness(sender.clone()).await;
    h.accept_for(2, 4).await; // frames 0-3: the app hidden later
    h.accept_for(1, 2).await; // frames 4-5: batch 1 in flight
    assert_eq!(
        h.discard_events(&[2]).await,
        0,
        "the in-flight upload is left alone"
    );
    hold.add_permits(1); // ... and fails
    run_ready().await;
    assert_eq!(h.batches().await, vec!["failed"]);
    assert_eq!(
        h.event_frames(2).await,
        vec![("purged".to_string(), false); 4]
    );
    assert_eq!(
        h.event_frames(1).await,
        vec![("spilled".to_string(), true); 2]
    );
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 1);
    }
    hold.add_permits(1);
    run_ready().await;
    let received = sender.received();
    assert_eq!(received.len(), 2);
    assert_eq!(
        received[1].2,
        vec![jpeg(4), jpeg(5)],
        "only event 1's frames are resent"
    );
    assert_eq!(h.batches().await, vec!["done"]);
    assert_eq!(
        h.event_frames(2).await,
        vec![("purged".to_string(), false); 4]
    );
    assert_eq!(
        h.event_frames(1).await,
        vec![("uploaded".to_string(), false); 2]
    );
}

/// Defence in depth (R20 follow-up): a frame of a discarded event that
/// still reaches `accept` is dropped: no row, no bytes, no batch.
#[tokio::test]
async fn accept_drops_a_frame_of_a_discarded_event() {
    let sender = FakeSender::new();
    let h = harness(sender.clone()).await;
    assert_eq!(h.discard_events(&[2]).await, 0);
    h.accept_for(2, 1).await;
    assert!(h.event_frames(2).await.is_empty(), "no row written");
    assert!(h.batches().await.is_empty(), "no batch opened");
    assert_eq!(h.lock().await.frames.memory_frames(), 0);
    assert_eq!(h.pending_since().await, None);
    h.accept_for(1, 1).await;
    assert_eq!(
        h.event_frames(1).await,
        vec![("captured".to_string(), false)]
    );
}

/// M7: once summarising stopped (401/402), uploads pause: the next sealed
/// batch is spilled, not sent, and retries send nothing until the session
/// resumes summarising.
#[tokio::test]
async fn after_summarising_stopped_uploads_and_retries_pause_until_resumed() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Stopped(LlmError::Unauthorized)));
    sender.push(ok("After the new key"));
    let h = harness(sender.clone()).await;
    h.accept(6).await; // batch 1: stopped, spilled
    assert!(h.lock().await.frames.summarising_stopped());
    h.accept(6).await; // batch 2: sealed while stopped
    assert_eq!(sender.received().len(), 1, "batch 2 is not sent");
    assert_eq!(h.batches().await, vec!["failed", "failed"]);
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 0);
        frames.resume_summarising();
        assert!(!frames.summarising_stopped());
        assert_eq!(frames.retry_spilled(store, RetryScope::Failed).unwrap(), 2);
    }
    run_ready().await;
    assert_eq!(sender.received().len(), 3);
}

// ---- disk full: one notice per streak, shared with the session's sink ----

fn full() -> StoreError {
    StoreError::Io(std::io::Error::from_raw_os_error(28))
}

#[tokio::test]
async fn a_full_disk_while_sending_raises_one_disk_full_with_the_batch_error() {
    let h = harness(FakeSender::new()).await;
    h.fill_disk("UPDATE ON batches", "NEW.state = 'sending'")
        .await;
    h.accept(6).await;
    let notices = h.lock().await.frames.take_notices();
    assert_eq!(Harness::batch_errors(&notices), vec![1]);
    assert_eq!(Harness::disk_fulls(&notices), 1, "{notices:?}");
}

#[tokio::test]
async fn a_full_disk_at_retry_raises_one_disk_full_and_a_reset_allows_the_next() {
    let sender = FakeSender::new();
    sender.push(Err(BatchFailure::Failed(LlmError::Timeout)));
    sender.push(ok("Write code"));
    let h = harness(sender.clone()).await;
    h.accept(6).await;
    h.fill_disk("UPDATE ON batches", "NEW.state = 'sending'")
        .await;
    let retry = |h: &Harness| {
        let shared = h.shared.clone();
        async move {
            let mut guard = shared.lock().await;
            let State { store, frames } = &mut *guard;
            frames.take_notices();
            frames.retry_spilled(store, RetryScope::Failed).unwrap();
            frames.take_notices()
        }
    };
    let notices = retry(&h).await;
    assert_eq!(Harness::batch_errors(&notices), vec![1]);
    assert_eq!(Harness::disk_fulls(&notices), 1, "{notices:?}");
    let notices = retry(&h).await;
    assert_eq!(Harness::batch_errors(&notices), vec![1], "still failing");
    assert_eq!(
        Harness::disk_fulls(&notices),
        0,
        "same streak: not repeated"
    );

    h.heal_disk().await;
    let notices = retry(&h).await;
    assert_eq!(Harness::batch_errors(&notices), Vec::<i64>::new());
    run_ready().await;
    assert_eq!(h.batches().await, vec!["done"], "a store write succeeded");

    // A second full-disk event after a successful write is a new streak.
    h.accept(6).await;
    h.fill_disk("UPDATE ON batches", "NEW.state = 'sending'")
        .await;
    h.accept(6).await;
    let notices = h.lock().await.frames.take_notices();
    assert_eq!(Harness::disk_fulls(&notices), 1, "{notices:?}");
}

#[tokio::test]
async fn a_sink_failure_and_a_batch_spill_failure_share_one_disk_full() {
    let h = harness(FakeSender::new()).await;
    h.fill_disk("INSERT ON frames", "1").await;
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        let now = T0;
        let err = frames
            .accept(
                store,
                Frame {
                    event_id: 1,
                    jpeg: jpeg(0),
                    captured_at_ms: now,
                    dhash: 0,
                },
            )
            .unwrap_err();
        assert!(err.is_disk_full(), "{err:?}");
        frames.note_disk_full(&err); // what the session's sink does
        frames.note_disk_full(&full()); // a spill failing in the same streak
        assert_eq!(Harness::disk_fulls(&frames.take_notices()), 1);
    }
}

async fn drain_disk_fulls(h: &Harness) -> usize {
    let notices = h.lock().await.frames.take_notices();
    Harness::disk_fulls(&notices)
}

async fn retry_failed(h: &Harness) {
    {
        let mut guard = h.lock().await;
        let State { store, frames } = &mut *guard;
        frames.retry_spilled(store, RetryScope::Failed).unwrap();
    }
    run_ready().await;
}

#[tokio::test]
async fn a_full_disk_found_while_sealing_stays_noted_after_the_row_insert() {
    let h = harness(FakeSender::new()).await;
    h.fill_disk("UPDATE ON batches", "NEW.state = 'sending'")
        .await;
    h.lock()
        .await
        .store
        .conn()
        .execute_batch(
            "CREATE TRIGGER full_spill BEFORE UPDATE ON frames WHEN NEW.state = 'spilled'
             BEGIN INSERT INTO filler VALUES (zeroblob(1000000)); END;",
        )
        .unwrap();
    h.accept(6).await; // the sixth row seals the batch; send and spill fail
    assert_eq!(drain_disk_fulls(&h).await, 1);
    // The streak is still open: the same full disk is not announced again.
    h.lock().await.frames.note_disk_full(&full());
    assert_eq!(drain_disk_fulls(&h).await, 0);
}

#[tokio::test]
async fn only_a_write_that_grows_storage_ends_the_disk_full_streak() {
    let sender = FakeSender::new();
    for _ in 0..5 {
        sender.push(ok("Write code"));
    }
    let h = harness(sender).await;
    // The send succeeds but its result cannot be stored: disk full. The
    // frames spill (a write that grows storage), which ends that streak.
    h.fill_disk("INSERT ON tasks", "1").await;
    h.accept(6).await;
    run_ready().await;
    assert_eq!(drain_disk_fulls(&h).await, 1);
    retry_failed(&h).await; // `sending` is set, the result fails again
    assert_eq!(
        drain_disk_fulls(&h).await,
        1,
        "a new streak after the spill"
    );
    retry_failed(&h).await;
    assert_eq!(
        drain_disk_fulls(&h).await,
        0,
        "the in-place `sending` update did not end the streak"
    );

    // Space returns and a result is stored: a growing write ends it.
    h.heal_disk().await;
    retry_failed(&h).await;
    assert_eq!(h.batches().await, vec!["done"]);
    h.fill_disk("INSERT ON tasks", "1").await;
    h.accept(6).await;
    run_ready().await;
    assert_eq!(drain_disk_fulls(&h).await, 1);
}

#[test]
fn batch_progress_counts_resolved_batches() {
    let store = Store::open_in_memory().unwrap();
    assert_eq!(
        batch_progress(&store, 1).unwrap(),
        BatchProgress {
            resolved: 0,
            total: 0
        },
        "no batches yet"
    );
    store
        .conn()
        .execute_batch(&format!(
            "INSERT INTO sessions(id, started_at, state) VALUES (1, {T0}, 'summarizing'),
                                                                (2, {T0}, 'idle');
             INSERT INTO batches(session_id, state, opened_at) VALUES
               (1, 'done', {T0}), (1, 'done', {T0}), (1, 'failed', {T0}),
               (1, 'failed_permanent', {T0}), (1, 'sending', {T0}), (1, 'sending', {T0}),
               (1, 'open', {T0}),
               (2, 'done', {T0}), (2, 'sending', {T0});"
        ))
        .unwrap();
    assert_eq!(
        batch_progress(&store, 1).unwrap(),
        BatchProgress {
            resolved: 4,
            total: 7
        }
    );
    assert_eq!(
        batch_progress(&store, 2).unwrap(),
        BatchProgress {
            resolved: 1,
            total: 2
        },
        "per session"
    );
}
