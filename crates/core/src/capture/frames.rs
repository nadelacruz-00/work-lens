//! Memory-first frame lifecycle (spec "Frame lifecycle", FRAME and BATCH
//! state machines, 4c, 4d).
//!
//! ```text
//! FRAME:  captured(mem) --batch sent--> uploaded --> deleted
//!               |                          ^
//!               +--failure/cap/exit--> spilled(encrypted) --retry--+
//!                                         |--24 h / Discard--> purged
//!   invalid: spilled -> captured (a spilled frame is never reloaded into the
//!            memory cap; a retry decrypts the blob straight into an upload)
//!
//! BATCH:  open --6 frames | 10 min--> sending --ok--> done
//!                                       |--retry<=3--+ (back to sending)
//!                                       +--3 fails | offline | cap--> failed
//!                                              --retry trigger--> sending
//!                       refusal/empty after 3 --> failed_permanent
//!                       (user action: Retry / Discard / fallback model)
//! ```
//!
//! [`FrameStore`] receives the frames the capture policy keeps (through
//! [`FrameParts`], its [`FrameSink`]) and owns them until they are uploaded,
//! spilled or lost:
//!
//! * **Batching.** Frames are held in memory in the open batch, which is
//!   sent at [`BATCH_FRAMES`] (6) frames or [`BATCH_WINDOW_MS`] (10 min)
//!   after its first frame, whichever comes first. Sending goes through a
//!   caller-supplied [`BatchSender`] ([`SummariseSender`] wraps S2's
//!   [`summarise_batch`] with its retry policy; tests use a fake).
//! * **Success:** in one transaction (R19) the frames become `uploaded`,
//!   the batch `done`, and the session's tasks are re-read, merged with
//!   `merge_incremental` and replaced (R6); the bytes are then dropped. If
//!   that transaction fails it rolls back and the batch is failed and
//!   spilled ([`FrameNotice::BatchError`]). Every attempt's call record is
//!   persisted first, with `record_calls` in its own transaction (R5): the
//!   calls were spent whatever happens to the result.
//! * **Failure:** `BatchFailure::Failed` / `Stopped` → batch `failed`;
//!   `Permanent` (refusal, empty, rejected, `EmptyFrame`) →
//!   `failed_permanent`. Either way the frames are spilled encrypted
//!   (`WLF1` envelope, [`super::envelope`]) and kept 24 h. `Stopped` also
//!   raises [`FrameNotice::SummarisingStopped`], pauses uploads and retries
//!   (a sealed batch is spilled) until [`FrameStore::resume_summarising`],
//!   and tells the host ([`FrameHost::summarising_stopped`]).
//! * **No frame key** (keystore locked/absent): a spill drops the bytes, the
//!   rows become `purged` with no bytes, and [`FrameNotice::FramesLost`]
//!   records the loss with a [`LossReason`] (key unavailable, encryption
//!   failed, or an envelope that no longer opens at retry). Plaintext is
//!   never written.
//! * **Errors** building or marking a batch `sending` never drop frames: the
//!   batch is failed and spilled (a retried batch keeps its spilled frames)
//!   with [`FrameNotice::BatchError`]; so is a batch whose upload task
//!   panicked (reaped at the next dispatch or by Stop).
//! * **Memory cap** ([`MEMORY_CAP_FRAMES`] frames or [`MEMORY_CAP_BYTES`]):
//!   reaching it is a failure. It counts the open batch and in-flight
//!   uploads but spills only the oldest unsent frames (the open batch
//!   becomes `failed`); an in-flight batch is never spilled by the cap.
//! * **Retry / purge / discard / exit:** [`FrameStore::retry_spilled`]
//!   decrypts spilled blobs straight into an upload (never back into
//!   memory); [`FrameStore::purge_expired`] purges spills older than 24 h,
//!   [`FrameStore::discard_spilled`] all of them;
//!   [`FrameStore::spill_all_on_exit`] spills everything held in memory;
//!   [`FrameStore::discard_event_frames`] (R20) drops a hidden app's unsent
//!   frames, purges its spilled bytes and, for the store's life, purges
//!   instead of spilling or retrying any of its frames later (an in-flight
//!   upload is not stopped; if it succeeds it is stored as usual).
//! * **Crash loss:** [`PENDING_SINCE_KEY`] holds the capture time of the
//!   oldest frame held only in memory (written with the first unsent frame,
//!   cleared once memory holds none). It stays set while an upload is in
//!   flight, since a crash then loses that batch too (ruling: later than
//!   the brief's "cleared on send", deliberately). At the next launch
//!   [`lost_frames_on_launch`] resets interrupted batches and reports
//!   `HH:MM - HH:MM` of the frames lost.
//!
//! # State machines vs the schema
//!
//! `frames.state`: `captured` (row written on accept, bytes in memory only)
//! → `uploaded` (bytes dropped) | `spilled` (`bytes_encrypted` set, the only
//! state with bytes, as the schema CHECK requires) → `uploaded` (retry or a
//! late upload success; blob deleted) | `purged` (24 h, Discard, no key, a
//! crash). `spilled → captured` never happens. "deleted" in the spec is the
//! bytes being dropped; the row stays as `uploaded`.
//!
//! `batches.state`: `open` → `sending` (6 frames, 10 min, Stop's flush, a
//! retry) → `done` | `failed` | `failed_permanent`; `open` → `failed` on the
//! memory cap, at exit or after Stop. `attempts` adds the LLM attempts of
//! each send (S2 retries inside one send).
//!
//! # Locking (spec 4c, 4d)
//!
//! The store lives in the session state beside the `Store`, behind the
//! session's one `tokio::sync::Mutex` (the state implements [`FrameHost`];
//! call [`FrameStore::attach`] once with that mutex). Every frame and batch
//! transition runs under that mutex: the caller holds it for the public
//! methods; the upload tasks (in a `JoinSet`) and the batch window timers
//! lock it themselves, holding only a `Weak` while they wait. The sender is
//! awaited without the mutex.
//!
//! * **4d:** a spill only touches rows still `captured`, so an uploaded frame
//!   is never spilled; an upload success moves `captured` and `spilled` rows
//!   to `uploaded` and is a no-op on rows already `uploaded`, so a spilled
//!   frame's blob is deleted exactly once, in either order.
//! * **4c:** Stop calls [`FrameStore::close_queue`] (the open batch is sent
//!   as the last send; afterwards nothing is sent and a late batch is
//!   spilled), then [`FrameStore::await_in_flight`] with
//!   [`STOP_CEILING_MS`], which awaits the `JoinSet` without the mutex.
//!   Uploads still running at the ceiling are aborted, marked `failed` and
//!   spilled. Pass 2 runs after it returns: no batch is left `sending`.
//!   [`FrameStore::await_uploads`] waits the same way without closing the
//!   queue, so the session's Stop can retry failed spills afterwards.
//!
//! Encryption runs under the mutex: AES-GCM costs well under a millisecond
//! per frame, so a 6-frame batch is negligible; the worst case (an exit
//! spill at the 96 MB cap) blocks the session for tens of milliseconds.
//!
//! # Known costs (documented, by ruling)
//!
//! * **In-flight memory.** The cap counts FrameStore's own copy of each
//!   frame. An upload also holds the bytes it was handed (cloned into the
//!   request, then base64-encoded for the API), so while uploads run the
//!   real footprint is about 2-3x the counted bytes. Uploads are not
//!   limited in number; the session cap of 400 frames bounds them.
//! * **Aborted uploads lose their call records.** `summarise_batch` returns
//!   its calls only when it finishes; an upload aborted at the Stop ceiling
//!   (or by dropping the store) records none of the attempts it made.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};

use tokio::sync::Mutex;
use tokio::task::{AbortHandle, JoinHandle, JoinSet};

use super::CaptureError;
use super::envelope::{self, FrameAad, FrameKey};
use super::policy::{Frame, FrameSink};
use crate::BoxFuture;
use crate::llm::client::LlmClient;
use crate::llm::error::LlmError;
use crate::llm::pass1_prompt::{BatchContext, Pass1Frame};
use crate::llm::timeline::TimelineEntry;
use crate::llm::timeline::merge_incremental;
use crate::llm::{
    BatchFailure, BatchInput, RetryPolicy, Sleeper, SummariseReport, record_calls, summarise_batch,
};
use crate::store::{Store, StoreError};
use crate::tasks::{replace_session_tasks_in, session_tasks, session_tasks_in};
use crate::telemetry::counters;
use crate::time::{Clock, Millis};

/// A batch is sent once it holds this many frames ...
pub const BATCH_FRAMES: usize = 6;
/// ... or this long after its first frame, whichever comes first.
pub const BATCH_WINDOW_MS: u64 = 10 * 60_000;
/// Frames held in memory before the oldest unsent batch is spilled.
pub const MEMORY_CAP_FRAMES: usize = 300;
/// Bytes held in memory before the oldest unsent batch is spilled.
pub const MEMORY_CAP_BYTES: usize = 96 * 1024 * 1024;
/// Spilled bytes are purged this long after the spill.
pub const SPILL_RETENTION_MS: Millis = 24 * 3_600_000;
/// Stop waits at most this long for in-flight uploads (4c).
pub const STOP_CEILING_MS: u64 = 60_000;
/// Settings key: capture time of the oldest frame held only in memory.
pub const PENDING_SINCE_KEY: &str = "frames.pending_since";

/// Batching, memory cap and retention; [`Default`] holds the spec's values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameConfig {
    pub batch_frames: usize,
    pub batch_window_ms: u64,
    pub memory_cap_frames: usize,
    pub memory_cap_bytes: usize,
    pub spill_retention_ms: Millis,
}

impl Default for FrameConfig {
    fn default() -> Self {
        Self {
            batch_frames: BATCH_FRAMES,
            batch_window_ms: BATCH_WINDOW_MS,
            memory_cap_frames: MEMORY_CAP_FRAMES,
            memory_cap_bytes: MEMORY_CAP_BYTES,
            spill_retention_ms: SPILL_RETENTION_MS,
        }
    }
}

/// One batch ready for pass 1: what [`summarise_batch`] needs besides the
/// model settings the sender holds.
pub struct OutgoingBatch {
    pub batch_id: i64,
    pub frames: Vec<Pass1Frame>,
    pub context: BatchContext,
    pub batch_end_ms: Millis,
}

impl std::fmt::Debug for OutgoingBatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingBatch")
            .field("batch_id", &self.batch_id)
            .field("frames", &self.frames)
            .field("context", &self.context)
            .field("batch_end_ms", &self.batch_end_ms)
            .finish()
    }
}

/// Sends one batch through pass 1. Production: [`SummariseSender`]; tests
/// pass a fake. Called without the session mutex held.
pub trait BatchSender: Send + Sync {
    fn send(&self, batch: OutgoingBatch) -> BoxFuture<'_, SummariseReport>;
}

/// [`BatchSender`] over S2's [`summarise_batch`].
pub struct SummariseSender {
    pub client: Arc<dyn LlmClient>,
    pub clock: Arc<dyn Clock>,
    pub sleeper: Arc<dyn Sleeper>,
    pub policy: RetryPolicy,
    pub model: String,
    pub fallback_models: Vec<String>,
    pub never_include: Vec<String>,
}

impl BatchSender for SummariseSender {
    fn send(&self, batch: OutgoingBatch) -> BoxFuture<'_, SummariseReport> {
        Box::pin(async move {
            let input = BatchInput {
                batch_id: batch.batch_id,
                frames: batch.frames,
                context: batch.context,
                batch_end_ms: batch.batch_end_ms,
                model: self.model.clone(),
                fallback_models: self.fallback_models.clone(),
                never_include: self.never_include.clone(),
            };
            summarise_batch(
                self.client.as_ref(),
                self.clock.as_ref(),
                self.sleeper.as_ref(),
                &input,
                &self.policy,
            )
            .await
        })
    }
}

/// The parts of the session state the frame store's tasks need, borrowed
/// together under the session mutex.
pub struct FrameParts<'a> {
    pub frames: &'a mut FrameStore,
    pub store: &'a Store,
}

/// Implemented by the session state that holds the frame store and the
/// `Store` behind one `tokio::sync::Mutex`.
pub trait FrameHost: Send + 'static {
    fn frame_parts(&mut self) -> FrameParts<'_>;

    /// Summarising just stopped (401/402): the session pauses capture
    /// (`key_rejected`). Called under the mutex, once per stop.
    fn summarising_stopped(&mut self) {}
}

/// What the frame store reports to the session (drained by
/// [`FrameStore::take_notices`]).
#[derive(Debug, Clone, PartialEq)]
pub enum FrameNotice {
    /// Frames of `batch_id` were spilled encrypted.
    Spilled { batch_id: i64, frames: usize },
    /// Frames were dropped (rows `purged`, no bytes written); `reason` says
    /// why.
    FramesLost {
        batch_id: i64,
        frames: usize,
        reason: LossReason,
    },
    /// Unauthorized or out of credits: the session should stop summarising.
    SummarisingStopped { batch_id: i64, error: LlmError },
    /// A store or build error kept the batch from being sent or its result
    /// from being stored: the batch is `failed` and its frames spilled.
    BatchError { batch_id: i64, reason: String },
    /// A capture failed or reached a cap (forwarded from the capture policy).
    Capture { event_id: i64, error: CaptureError },
    /// A kept frame could not be stored (a store error); its bytes are
    /// gone. Raised by the session's sink, once per failure streak.
    FrameNotStored { event_id: i64, reason: String },
    /// The disk is full (a store error for which `is_disk_full` holds), in
    /// addition to the notice for the failed operation; once per failure
    /// streak. The shell pauses capture as `disk_full`.
    DiskFull,
}

/// Why frames were lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossReason {
    /// No frame key (keystore locked or absent): a spill could not encrypt.
    KeyUnavailable,
    /// Encrypting a frame failed (CSPRNG or cipher error).
    EncryptionFailed,
    /// A spilled envelope did not open at retry (another key, corruption).
    UnreadableEnvelope,
}

/// What [`FrameStore::await_in_flight`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StopReport {
    /// Uploads still running at the ceiling: marked failed and spilled.
    pub stragglers: usize,
}

/// A frame held in memory, with its `frames` row id.
struct MemFrame {
    id: i64,
    event_id: i64,
    captured_at_ms: Millis,
    jpeg: Vec<u8>,
}

impl MemFrame {
    fn aad(&self) -> FrameAad {
        FrameAad {
            frame_id: self.id,
            event_id: self.event_id,
            captured_at_ms: self.captured_at_ms,
        }
    }
}

/// The batch collecting frames.
struct OpenBatch {
    id: i64,
    frames: Vec<MemFrame>,
    timer: Option<JoinHandle<()>>,
}

/// A batch whose upload task is running.
struct InFlight {
    /// The plaintext frames still held in memory (empty for a retry from
    /// spilled blobs, or once spilled meanwhile).
    frames: Vec<MemFrame>,
    abort: AbortHandle,
}

/// The memory-first frame store of one session; see the module docs.
pub struct FrameStore {
    session_id: i64,
    config: FrameConfig,
    sender: Arc<dyn BatchSender>,
    clock: Arc<dyn Clock>,
    sleeper: Arc<dyn Sleeper>,
    key: Option<FrameKey>,
    shared: Option<Weak<Mutex<dyn FrameHost>>>,
    open: Option<OpenBatch>,
    in_flight: BTreeMap<i64, InFlight>,
    uploads: JoinSet<()>,
    closed: bool,
    notices: Vec<FrameNotice>,
    /// Events whose frames were discarded (R20), for the store's life: any
    /// later spill or retry purges their frames instead.
    discarded_events: BTreeSet<i64>,
    /// Summarising stopped (401/402): uploads and retries paused.
    stopped: bool,
    /// Summarising has just stopped; taken by the host once.
    stop_signal: bool,
    /// A [`FrameNotice::DiskFull`] was raised and no spill has succeeded
    /// since (one notice per failure streak).
    disk_full_noted: bool,
}

impl FrameStore {
    pub fn new(
        session_id: i64,
        config: FrameConfig,
        sender: Arc<dyn BatchSender>,
        clock: Arc<dyn Clock>,
        sleeper: Arc<dyn Sleeper>,
    ) -> Self {
        Self {
            session_id,
            config,
            sender,
            clock,
            sleeper,
            key: None,
            shared: None,
            open: None,
            in_flight: BTreeMap::new(),
            uploads: JoinSet::new(),
            closed: false,
            notices: Vec::new(),
            discarded_events: BTreeSet::new(),
            stopped: false,
            stop_signal: false,
            disk_full_noted: false,
        }
    }

    /// The store takes the frames of recording `session_id` from now on and
    /// its queue is open again (after a Stop closed it). The store itself
    /// outlives recordings: uploads and retries already in flight, notices
    /// and the discarded events carry over. An open batch (none after Stop
    /// or exit) is sent or spilled first, under its own recording.
    pub fn begin_session(&mut self, store: &Store, session_id: i64) -> Result<(), StoreError> {
        self.flush(store)?;
        self.session_id = session_id;
        self.closed = false;
        Ok(())
    }

    /// Opens the queue again once Stop has drained it, so spills can be
    /// retried while idle. Nothing else is sent while idle (no capture).
    pub fn reopen_queue(&mut self) {
        self.closed = false;
    }

    /// Hands in the session mutex this store lives behind.
    pub fn attach<H: FrameHost>(&mut self, shared: &Arc<Mutex<H>>) {
        let erased: Arc<Mutex<dyn FrameHost>> = shared.clone();
        self.shared = Some(Arc::downgrade(&erased));
    }

    /// Sets (or clears) the frame key.
    pub fn set_frame_key(&mut self, key: Option<FrameKey>) {
        self.key = key;
    }

    /// Summarising stopped (401/402, [`FrameNotice::SummarisingStopped`]):
    /// until [`Self::resume_summarising`], a sealed batch is spilled instead
    /// of sent and spills are not retried.
    pub fn summarising_stopped(&self) -> bool {
        self.stopped
    }

    /// The key was fixed: batches are sent and spills retried again.
    pub fn resume_summarising(&mut self) {
        if std::mem::take(&mut self.stopped) {
            tracing::info!("summarising resumed");
        }
    }

    /// True once after summarising stopped (the host pauses capture).
    pub fn take_stop_signal(&mut self) -> bool {
        std::mem::take(&mut self.stop_signal)
    }

    /// Whether a frame key is held.
    pub fn has_frame_key(&self) -> bool {
        self.key.is_some()
    }

    /// A kept frame from the capture policy: written as a `captured` row
    /// (no bytes) and held in memory in the open batch, which is sent at
    /// [`FrameConfig::batch_frames`] frames. A frame of an event whose
    /// frames were discarded ([`Self::discard_event_frames`]) is dropped.
    pub fn accept(&mut self, store: &Store, frame: Frame) -> Result<(), StoreError> {
        if self.discarded_events.contains(&frame.event_id) {
            // Defence in depth (R20): the session stops capture before it
            // discards an event's frames, so this should not happen.
            tracing::debug!(
                event_id = frame.event_id,
                "frame of a discarded event dropped"
            );
            return Ok(());
        }
        let now = self.clock.now_ms();
        let batch_id = match &self.open {
            Some(open) => open.id,
            None => {
                store.conn().execute(
                    "INSERT INTO batches(session_id, state, opened_at) VALUES (?1, 'open', ?2)",
                    rusqlite::params![self.session_id, now],
                )?;
                let id = store.conn().last_insert_rowid();
                let timer = self.arm_window(id);
                self.open = Some(OpenBatch {
                    id,
                    frames: Vec::new(),
                    timer,
                });
                id
            }
        };
        store.conn().execute(
            "INSERT INTO frames(event_id, batch_id, captured_at, dhash, state)
             VALUES (?1, ?2, ?3, ?4, 'captured')",
            rusqlite::params![
                frame.event_id,
                batch_id,
                frame.captured_at_ms,
                dhash_to_sql(frame.dhash)
            ],
        )?;
        let id = store.conn().last_insert_rowid();
        // The row grew the store: a full-disk streak is over (a failure
        // found below, while sealing, raises a fresh notice).
        self.disk_full_noted = false;
        let full = self.open.as_mut().is_some_and(|open| {
            open.frames.push(MemFrame {
                id,
                event_id: frame.event_id,
                captured_at_ms: frame.captured_at_ms,
                jpeg: frame.jpeg,
            });
            open.frames.len() >= self.config.batch_frames
        });
        if full || self.closed {
            // After Stop nothing is sent: a late frame is spilled at once.
            self.seal_open(store)?;
        }
        self.enforce_memory_cap(store)?;
        self.sync_pending_since(store)
    }

    /// A capture failure or cap, forwarded as a notice.
    pub fn capture_error(&mut self, event_id: i64, error: &CaptureError) {
        self.notices.push(FrameNotice::Capture {
            event_id,
            error: error.clone(),
        });
    }

    /// Sends the open batch now, whatever its size.
    pub fn flush(&mut self, store: &Store) -> Result<(), StoreError> {
        self.seal_open(store)?;
        self.sync_pending_since(store)
    }

    /// Stop, step 1 (4c): sends the open batch as the last send, then closes
    /// the queue. From now on no batch is sent: a batch sealed later (a late
    /// frame, its window) becomes `failed` and is spilled. Idempotent.
    pub fn close_queue(&mut self, store: &Store) -> Result<(), StoreError> {
        if !self.closed {
            self.flush(store)?;
            self.closed = true;
        }
        Ok(())
    }

    /// Stop, step 2 (4c): waits, without holding the session mutex, until
    /// every in-flight upload has resolved (each applies its own result
    /// under the mutex) or `ceiling_ms` ([`STOP_CEILING_MS`]) has passed on
    /// the store's sleeper. Uploads still running then are aborted, marked
    /// failed and their frames spilled. Closes the queue first if
    /// [`Self::close_queue`] was not called. Pass 2 may run once this
    /// returns: no batch is left `sending`.
    pub async fn await_in_flight<H: FrameHost>(
        shared: &Arc<Mutex<H>>,
        ceiling_ms: u64,
    ) -> Result<StopReport, StoreError> {
        Self::await_in_flight_or(shared, ceiling_ms, std::future::pending()).await
    }

    /// [`Self::await_in_flight`] that also stops waiting when `give_up`
    /// completes (Stop cancelled): the uploads still running are then
    /// aborted, failed and spilled the same way.
    pub async fn await_in_flight_or<H: FrameHost>(
        shared: &Arc<Mutex<H>>,
        ceiling_ms: u64,
        give_up: impl Future<Output = ()>,
    ) -> Result<StopReport, StoreError> {
        {
            let mut guard = shared.lock().await;
            let parts = guard.frame_parts();
            parts.frames.close_queue(parts.store)?;
        }
        Self::await_uploads_or(shared, ceiling_ms, give_up).await
    }

    /// Waits like [`Self::await_in_flight`] (same ceiling, stragglers failed
    /// and spilled) but leaves the queue open, so Stop can still retry the
    /// spills of uploads that failed meanwhile (spec F4).
    pub async fn await_uploads<H: FrameHost>(
        shared: &Arc<Mutex<H>>,
        ceiling_ms: u64,
    ) -> Result<StopReport, StoreError> {
        Self::await_uploads_or(shared, ceiling_ms, std::future::pending()).await
    }

    /// [`Self::await_uploads`] that also stops waiting when `give_up`
    /// completes (Stop cancelled).
    pub async fn await_uploads_or<H: FrameHost>(
        shared: &Arc<Mutex<H>>,
        ceiling_ms: u64,
        give_up: impl Future<Output = ()>,
    ) -> Result<StopReport, StoreError> {
        let (mut uploads, sleeper, awaited) = {
            let mut guard = shared.lock().await;
            let parts = guard.frame_parts();
            (
                std::mem::take(&mut parts.frames.uploads),
                parts.frames.sleeper.clone(),
                parts
                    .frames
                    .in_flight
                    .keys()
                    .copied()
                    .collect::<BTreeSet<i64>>(),
            )
        };
        let mut deadline = sleeper.sleep_ms(ceiling_ms);
        let mut give_up = std::pin::pin!(give_up);
        let mut failed_tasks = Vec::new();
        let mut reason = "stop: the upload did not finish within 60 s";
        loop {
            tokio::select! {
                biased;
                joined = uploads.join_next() => match joined {
                    None => break,
                    Some(Err(e)) => failed_tasks.push(e),
                    Some(Ok(())) => {}
                },
                () = &mut deadline => break,
                () = &mut give_up => {
                    reason = "stop cancelled before the upload finished";
                    break;
                }
            }
        }
        // Dropping the set aborts what is still running; the stragglers'
        // results can no longer be applied.
        uploads.abort_all();
        drop(uploads);
        let mut guard = shared.lock().await;
        let parts = guard.frame_parts();
        for e in failed_tasks {
            parts.frames.on_task_error(parts.store, e);
        }
        // Only the uploads awaited here can be stragglers: one dispatched
        // meanwhile (the queue may be open) is in the store's own set.
        let stragglers = parts
            .frames
            .fail_stragglers(parts.store, &awaited, reason)?;
        Ok(StopReport { stragglers })
    }

    /// Stop was dropped mid-wait (its future aborted): every upload still
    /// in flight is aborted, failed and its frames spilled, so no batch is
    /// left `sending`. Returns how many there were.
    pub fn fail_in_flight(&mut self, store: &Store) -> Result<usize, StoreError> {
        self.uploads.abort_all();
        let all: BTreeSet<i64> = self.in_flight.keys().copied().collect();
        self.fail_stragglers(store, &all, "stop cancelled before the upload finished")
    }

    /// App exit: closes the queue and spills every frame held in memory
    /// (open batch and in-flight uploads), marking their batches failed. An
    /// upload that still succeeds afterwards marks its frames uploaded and
    /// deletes their blobs (spec 4d). Returns the frames spilled.
    pub fn spill_all_on_exit(&mut self, store: &Store) -> Result<usize, StoreError> {
        self.closed = true;
        let mut spilled = 0;
        let in_flight: Vec<(i64, Vec<MemFrame>)> = self
            .in_flight
            .iter_mut()
            .map(|(id, f)| (*id, std::mem::take(&mut f.frames)))
            .collect();
        for (batch_id, frames) in in_flight {
            self.fail_batch(store, batch_id, "app exit before the upload finished")?;
            spilled += self.spill(store, batch_id, frames)?;
        }
        if let Some(open) = self.open.take() {
            if let Some(timer) = open.timer {
                timer.abort();
            }
            self.fail_batch(store, open.id, "app exit")?;
            spilled += self.spill(store, open.id, open.frames)?;
        }
        self.sync_pending_since(store)?;
        Ok(spilled)
    }

    /// Notices since the last call.
    pub fn take_notices(&mut self) -> Vec<FrameNotice> {
        std::mem::take(&mut self.notices)
    }

    /// Frames held in memory (open batch and in-flight uploads).
    pub fn memory_frames(&self) -> usize {
        self.open.as_ref().map_or(0, |o| o.frames.len())
            + self
                .in_flight
                .values()
                .map(|f| f.frames.len())
                .sum::<usize>()
    }

    /// Uploads running.
    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    /// Collects finished upload tasks so the set holds only running ones;
    /// a task that panicked fails its batch (see [`Self::on_task_error`]).
    fn reap(&mut self, store: &Store) {
        while let Some(joined) = self.uploads.try_join_next() {
            if let Err(e) = joined {
                self.on_task_error(store, e);
            }
        }
    }

    /// An upload task ended without applying its result. A panic (in the
    /// sender) is logged and its batch failed and spilled; a cancellation
    /// is ours (Stop, drop) and needs nothing.
    fn on_task_error(&mut self, store: &Store, error: tokio::task::JoinError) {
        if !error.is_panic() {
            return;
        }
        let task = error.id();
        let found = self
            .in_flight
            .iter()
            .find(|(_, f)| f.abort.id() == task)
            .map(|(id, _)| *id);
        let Some((batch_id, entry)) =
            found.and_then(|id| self.in_flight.remove(&id).map(|e| (id, e)))
        else {
            tracing::error!(error = %error, code = "upload_panicked", session_id = self.session_id, "an upload task panicked");
            return;
        };
        tracing::error!(batch_id, error = %error, code = "upload_panicked", session_id = self.session_id, "upload task panicked; spilling the batch");
        self.fail_and_spill(store, batch_id, entry.frames, "upload panicked");
        if let Err(e) = self.sync_pending_since(store) {
            tracing::error!(error = %e, code = "pending_since_failed", session_id = self.session_id, "pending_since not updated");
        }
    }

    /// After the Stop ceiling (or a cancelled Stop): every upload in
    /// `awaited` still in flight is failed with `reason` and its frames
    /// spilled. Returns how many there were.
    fn fail_stragglers(
        &mut self,
        store: &Store,
        awaited: &BTreeSet<i64>,
        reason: &str,
    ) -> Result<usize, StoreError> {
        let ids: Vec<i64> = self
            .in_flight
            .keys()
            .copied()
            .filter(|id| awaited.contains(id))
            .collect();
        let stragglers: Vec<(i64, InFlight)> = ids
            .into_iter()
            .filter_map(|id| self.in_flight.remove(&id).map(|e| (id, e)))
            .collect();
        let n = stragglers.len();
        for (batch_id, entry) in stragglers {
            entry.abort.abort();
            tracing::warn!(
                batch_id,
                reason,
                code = "upload_running_spill",
                session_id = self.session_id,
                "upload still running; spilling"
            );
            self.fail_batch(store, batch_id, reason)?;
            self.spill(store, batch_id, entry.frames)?;
        }
        self.sync_pending_since(store)?;
        Ok(n)
    }

    /// Memory cap (300 frames or 96 MB): reaching it is a failure. Counts
    /// every frame held in memory (open batch and in-flight uploads) but
    /// spills only the oldest UNSENT frames: the open batch becomes `failed`
    /// and is spilled. In-flight batches are never spilled by the cap (their
    /// upload holds its own copy, so spilling would free nothing; the upload
    /// decides their fate).
    fn enforce_memory_cap(&mut self, store: &Store) -> Result<(), StoreError> {
        let held = self
            .open
            .iter()
            .flat_map(|o| o.frames.iter())
            .chain(self.in_flight.values().flat_map(|f| f.frames.iter()));
        let (frames, bytes) = held.fold((0usize, 0usize), |(n, b), f| (n + 1, b + f.jpeg.len()));
        if frames < self.config.memory_cap_frames && bytes < self.config.memory_cap_bytes {
            return Ok(());
        }
        let Some(open) = self.open.take() else {
            return Ok(());
        };
        tracing::warn!(
            frames,
            memory_bytes = bytes,
            batch_id = open.id,
            code = "memory_cap_spill",
            session_id = self.session_id,
            "frame memory cap reached; spilling the unsent batch"
        );
        if let Some(timer) = open.timer {
            timer.abort();
        }
        self.fail_batch(store, open.id, "memory cap reached")?;
        self.spill(store, open.id, open.frames)?;
        Ok(())
    }

    /// Marks `batch_id` failed with `reason`.
    fn fail_batch(&self, store: &Store, batch_id: i64, reason: &str) -> Result<(), StoreError> {
        store.conn().execute(
            "UPDATE batches SET state = 'failed', closed_at = COALESCE(closed_at, ?2), last_error = ?3
             WHERE id = ?1",
            rusqlite::params![batch_id, self.clock.now_ms(), reason],
        )?;
        Ok(())
    }

    /// Starts the timer that sends batch `batch_id` once
    /// [`FrameConfig::batch_window_ms`] has passed since its first frame.
    fn arm_window(&self, batch_id: i64) -> Option<JoinHandle<()>> {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!(
                batch_id,
                code = "batch_timer_no_runtime",
                session_id = self.session_id,
                "no tokio runtime: batch window timer not armed"
            );
            return None;
        };
        let shared = self.shared.clone();
        let sleeper = self.sleeper.clone();
        let window_ms = self.config.batch_window_ms;
        let session_id = self.session_id;
        Some(runtime.spawn(async move {
            sleeper.sleep_ms(window_ms).await;
            let Some(state) = shared.and_then(|w| w.upgrade()) else {
                return;
            };
            let mut guard = state.lock().await;
            let parts = guard.frame_parts();
            if let Err(e) = parts.frames.on_window_elapsed(parts.store, batch_id) {
                tracing::error!(batch_id, error = %e, code = "batch_window_send_failed", session_id, "batch window send failed");
            }
        }))
    }

    /// The window of `batch_id` elapsed: send it if it is still open.
    fn on_window_elapsed(&mut self, store: &Store, batch_id: i64) -> Result<(), StoreError> {
        if self.open.as_ref().is_some_and(|o| o.id == batch_id) {
            self.seal_open(store)?;
        }
        self.sync_pending_since(store)
    }

    /// Closes the open batch and hands it to an upload task.
    fn seal_open(&mut self, store: &Store) -> Result<(), StoreError> {
        let Some(open) = self.open.take() else {
            return Ok(());
        };
        if let Some(timer) = open.timer {
            timer.abort();
        }
        if self.closed {
            tracing::warn!(
                batch_id = open.id,
                code = "sealed_after_stop",
                session_id = self.session_id,
                "batch sealed after Stop; spilling"
            );
            self.fail_batch(store, open.id, "queue closed")?;
            self.spill(store, open.id, open.frames)?;
            return Ok(());
        }
        if self.stopped {
            tracing::warn!(
                batch_id = open.id,
                code = "summarising_stopped_spill",
                session_id = self.session_id,
                "summarising stopped; spilling the batch"
            );
            self.fail_batch(store, open.id, "summarising stopped")?;
            self.spill(store, open.id, open.frames)?;
            return Ok(());
        }
        let now = self.clock.now_ms();
        // Build the request first; only a batch that can be sent is marked
        // `sending`. Any error fails and spills it (with a notice).
        let prepared = build_outgoing(
            store,
            self.session_id,
            open.id,
            open.frames
                .iter()
                .map(|f| (f.event_id, f.captured_at_ms, f.jpeg.clone())),
            now,
        )
        .and_then(|outgoing| {
            store.conn().execute(
                "UPDATE batches SET state = 'sending', closed_at = ?2 WHERE id = ?1",
                rusqlite::params![open.id, now],
            )?;
            Ok(outgoing)
        });
        match prepared {
            Ok(outgoing) => self.dispatch(store, open.id, open.frames, outgoing),
            Err(e) => {
                tracing::error!(batch_id = open.id, error = %e, code = "batch_not_sent", session_id = self.session_id, "batch not sent; spilling");
                self.note_disk_full(&e);
                self.fail_and_spill(store, open.id, open.frames, &format!("not sent: {e}"));
            }
        }
        Ok(())
    }

    /// Spawns the upload of `outgoing` into the `JoinSet`. Without a tokio
    /// runtime or an [`Self::attach`]ed session the batch cannot be sent: it
    /// is failed and its frames spilled.
    fn dispatch(
        &mut self,
        store: &Store,
        batch_id: i64,
        frames: Vec<MemFrame>,
        outgoing: OutgoingBatch,
    ) {
        let (Some(shared), Ok(runtime)) =
            (self.shared.clone(), tokio::runtime::Handle::try_current())
        else {
            tracing::error!(
                batch_id,
                code = "batch_no_host",
                session_id = self.session_id,
                "frame store not attached or no tokio runtime: batch not sent"
            );
            self.fail_and_spill(store, batch_id, frames, "not sent: no runtime");
            return;
        };
        self.reap(store);
        let sender = self.sender.clone();
        let task = async move {
            let report = sender.send(outgoing).await;
            deliver(&shared, batch_id, report).await;
        };
        let abort = self.uploads.spawn_on(task, &runtime);
        self.in_flight.insert(batch_id, InFlight { frames, abort });
    }

    /// An upload task finished (under the session mutex).
    fn on_sent(
        &mut self,
        store: &Store,
        batch_id: i64,
        report: SummariseReport,
    ) -> Result<(), StoreError> {
        let entry = self.in_flight.remove(&batch_id);
        if let Err(e) = record_calls(store, &report.calls) {
            tracing::error!(batch_id, error = %e, code = "llm_calls_not_recorded", session_id = self.session_id, "llm calls not recorded");
        }
        let attempts = i64::try_from(report.calls.len()).unwrap_or(i64::MAX);
        let now = self.clock.now_ms();
        if let Ok(outcome) = report.result {
            let frames = entry.map(|e| e.frames).unwrap_or_default();
            match self.store_success(store, batch_id, attempts, outcome.entries) {
                // The frames' bytes are dropped here.
                Ok(()) => {
                    counters().batches_ok.inc();
                    self.disk_full_noted = false;
                    drop(frames);
                }
                Err(e) => {
                    tracing::error!(batch_id, error = %e, code = "batch_result_not_stored", session_id = self.session_id, "batch result not stored; spilling");
                    self.note_disk_full(&e);
                    self.fail_and_spill(
                        store,
                        batch_id,
                        frames,
                        &format!("result not stored: {e}"),
                    );
                }
            }
        } else if let Err(failure) = report.result {
            // Failed / Stopped -> failed (retried later); Permanent (refusal,
            // empty, rejected, EmptyFrame per R5) -> failed_permanent. Every
            // failure spills; spilled bytes are kept 24 h either way.
            let (state, error) = match failure {
                BatchFailure::Permanent(e) => {
                    counters().batches_permanent.inc();
                    ("failed_permanent", e)
                }
                BatchFailure::Failed(e) => {
                    counters().batches_failed.inc();
                    ("failed", e)
                }
                BatchFailure::Stopped(e) => {
                    self.notices.push(FrameNotice::SummarisingStopped {
                        batch_id,
                        error: e.clone(),
                    });
                    if !self.stopped {
                        tracing::warn!(
                            batch_id,
                            code = "summarising_stopped",
                            session_id = self.session_id,
                            "summarising stopped: uploads paused"
                        );
                        self.stopped = true;
                        self.stop_signal = true;
                    }
                    counters().batches_failed.inc();
                    ("failed", e)
                }
            };
            tracing::warn!(batch_id, state, error = %error, code = "batch_failed", session_id = self.session_id, "batch failed; spilling its frames");
            store.conn().execute(
                "UPDATE batches SET state = ?5, attempts = attempts + ?2,
                   closed_at = COALESCE(closed_at, ?3), last_error = ?4
                 WHERE id = ?1",
                rusqlite::params![batch_id, attempts, now, error.to_string(), state],
            )?;
            self.spill(store, batch_id, entry.map(|e| e.frames).unwrap_or_default())?;
        }
        self.sync_pending_since(store)
    }

    /// R19: one transaction for a successful batch: its frames become
    /// `uploaded` (blobs deleted), the batch `done`, and the session's tasks
    /// are re-read, merged with `entries` and replaced. Any error rolls all
    /// of it back. (`record_calls` ran before, in its own transaction: the
    /// calls were spent whether or not the result can be stored.)
    fn store_success(
        &self,
        store: &Store,
        batch_id: i64,
        attempts: i64,
        entries: Vec<TimelineEntry>,
    ) -> Result<(), StoreError> {
        let now = self.clock.now_ms();
        let tx = store.conn().unchecked_transaction()?;
        tx.execute(
            "UPDATE frames SET state = 'uploaded', uploaded_at = ?2, bytes_encrypted = NULL
             WHERE batch_id = ?1 AND state IN ('captured', 'spilled')",
            rusqlite::params![batch_id, now],
        )?;
        tx.execute(
            "UPDATE batches SET state = 'done', attempts = attempts + ?2,
               closed_at = COALESCE(closed_at, ?3), last_error = NULL
             WHERE id = ?1",
            rusqlite::params![batch_id, attempts, now],
        )?;
        let session_id: i64 = tx.query_row(
            "SELECT session_id FROM batches WHERE id = ?1",
            [batch_id],
            |r| r.get(0),
        )?;
        let mut timeline = session_tasks_in(&tx, session_id)?;
        merge_incremental(&mut timeline, entries);
        replace_session_tasks_in(&tx, session_id, &timeline)?;
        tx.commit()?;
        Ok(())
    }

    /// An error kept `batch_id` from being sent or its result from being
    /// stored: best effort, mark it failed, spill `frames` (never drop them
    /// silently) and raise [`FrameNotice::BatchError`].
    fn fail_and_spill(
        &mut self,
        store: &Store,
        batch_id: i64,
        frames: Vec<MemFrame>,
        reason: &str,
    ) {
        if let Err(e) = self.fail_batch(store, batch_id, reason) {
            tracing::error!(batch_id, error = %e, code = "batch_not_marked_failed", session_id = self.session_id, "batch not marked failed");
        }
        if let Err(e) = self.spill(store, batch_id, frames) {
            tracing::error!(batch_id, error = %e, code = "frames_not_spilled", session_id = self.session_id, "frames not spilled");
            self.note_disk_full(&e);
        }
        self.notices.push(FrameNotice::BatchError {
            batch_id,
            reason: reason.to_string(),
        });
    }

    /// Raises [`FrameNotice::DiskFull`] for a full-disk `e`, once per streak.
    /// The streak is shared by the session's sink and every path of this
    /// store, independent of any other failure streak, and ends at the next
    /// write that grows storage (a frame row, a stored result, a spill). An
    /// in-place state update (`sending`) does not end it.
    pub fn note_disk_full(&mut self, e: &StoreError) {
        if e.is_disk_full() && !self.disk_full_noted {
            self.disk_full_noted = true;
            self.notices.push(FrameNotice::DiskFull);
        }
    }

    /// Spills `frames` of `batch_id` encrypted (spec 4d: only rows still
    /// `captured`; an uploaded or already spilled row is skipped). Without a
    /// frame key the frames are dropped and marked `purged`: no bytes are
    /// written. Returns the frames spilled.
    fn spill(
        &mut self,
        store: &Store,
        batch_id: i64,
        frames: Vec<MemFrame>,
    ) -> Result<usize, StoreError> {
        if frames.is_empty() {
            return Ok(0);
        }
        let now = self.clock.now_ms();
        // Encrypt first; a frame that cannot be sealed (no key, CSPRNG or
        // cipher failure) is dropped, never written in plaintext. A frame of
        // a discarded event (R20) is purged, never spilled.
        let mut sealed: Vec<(i64, Vec<u8>)> = Vec::with_capacity(frames.len());
        let mut no_key: Vec<i64> = Vec::new();
        let mut not_sealed: Vec<i64> = Vec::new();
        let mut discarded: Vec<i64> = Vec::new();
        for f in &frames {
            if self.discarded_events.contains(&f.event_id) {
                discarded.push(f.id);
                continue;
            }
            match self
                .key
                .as_ref()
                .map(|key| envelope::seal(key, &f.aad(), &f.jpeg))
            {
                Some(Ok(blob)) => sealed.push((f.id, blob)),
                Some(Err(e)) => {
                    tracing::error!(frame_id = f.id, error = %e, code = "frame_encrypt_failed", session_id = self.session_id, "frame encryption failed; frame dropped");
                    not_sealed.push(f.id);
                }
                None => no_key.push(f.id),
            }
        }
        drop(frames);
        let tx = store.conn().unchecked_transaction()?;
        let mut spilled = 0;
        for (id, blob) in &sealed {
            spilled += tx.execute(
                "UPDATE frames SET state = 'spilled', spilled_at = ?2, bytes_encrypted = ?3
                 WHERE id = ?1 AND state = 'captured'",
                rusqlite::params![id, now, blob],
            )?;
        }
        let purge = |ids: &[i64]| -> Result<usize, StoreError> {
            let mut n = 0;
            for id in ids {
                n += tx.execute(
                    "UPDATE frames SET state = 'purged' WHERE id = ?1 AND state = 'captured'",
                    [id],
                )?;
            }
            Ok(n)
        };
        let dropped_discarded = purge(&discarded)?;
        let dropped_no_key = purge(&no_key)?;
        let dropped_not_sealed = purge(&not_sealed)?;
        tx.commit()?;
        counters().frames_spilled.add(spilled as u64);
        counters()
            .frames_purged
            .add((dropped_discarded + dropped_no_key + dropped_not_sealed) as u64);
        if dropped_discarded > 0 {
            tracing::info!(
                batch_id,
                frames = dropped_discarded,
                "frames of hidden events purged, not spilled"
            );
        }
        if dropped_no_key > 0 {
            tracing::warn!(
                batch_id,
                frames = dropped_no_key,
                code = "frame_key_missing",
                session_id = self.session_id,
                "frame key unavailable: frames dropped, nothing written"
            );
            self.notices.push(FrameNotice::FramesLost {
                batch_id,
                frames: dropped_no_key,
                reason: LossReason::KeyUnavailable,
            });
        }
        if dropped_not_sealed > 0 {
            self.notices.push(FrameNotice::FramesLost {
                batch_id,
                frames: dropped_not_sealed,
                reason: LossReason::EncryptionFailed,
            });
        }
        self.disk_full_noted = false;
        if spilled > 0 {
            self.notices.push(FrameNotice::Spilled {
                batch_id,
                frames: spilled,
            });
        }
        Ok(spilled)
    }

    /// Writes the capture time of the oldest frame held only in memory to
    /// [`PENDING_SINCE_KEY`], or clears it when memory holds none.
    fn sync_pending_since(&self, store: &Store) -> Result<(), StoreError> {
        let oldest = self
            .open
            .iter()
            .flat_map(|o| o.frames.iter())
            .chain(self.in_flight.values().flat_map(|f| f.frames.iter()))
            .map(|f| f.captured_at_ms)
            .min();
        match oldest {
            Some(ms) => store.conn().execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                rusqlite::params![PENDING_SINCE_KEY, ms.to_string()],
            )?,
            None => store
                .conn()
                .execute("DELETE FROM settings WHERE key = ?1", [PENDING_SINCE_KEY])?,
        };
        Ok(())
    }
}

/// Applies an upload's report under the session mutex. A session dropped
/// meanwhile discards it.
async fn deliver(shared: &Weak<Mutex<dyn FrameHost>>, batch_id: i64, report: SummariseReport) {
    let Some(state) = shared.upgrade() else {
        tracing::warn!(
            batch_id,
            code = "batch_result_dropped",
            "batch result dropped: the session is gone"
        );
        return;
    };
    let mut guard = state.lock().await;
    let parts = guard.frame_parts();
    if let Err(e) = parts.frames.on_sent(parts.store, batch_id, report) {
        tracing::error!(batch_id, error = %e, code = "batch_result_not_stored_late", "batch result not stored");
    }
    if parts.frames.take_stop_signal() {
        guard.summarising_stopped();
    }
}

/// R7: `frames.dhash` (SQLite INTEGER, signed 64-bit) holds the u64 dHash's
/// bit pattern reinterpreted as an i64: `u64::MAX` is stored as -1.
/// [`dhash_from_sql`] is the exact inverse.
pub fn dhash_to_sql(dhash: u64) -> i64 {
    dhash as i64
}

/// The inverse of [`dhash_to_sql`].
pub fn dhash_from_sql(value: i64) -> u64 {
    value as u64
}

/// The request for `batch_id`: its frames, in order, annotated, and the
/// session context.
fn build_outgoing(
    store: &Store,
    session_id: i64,
    batch_id: i64,
    frames: impl Iterator<Item = (i64, Millis, Vec<u8>)>,
    batch_end_ms: Millis,
) -> Result<OutgoingBatch, StoreError> {
    let frames = frames
        .enumerate()
        .map(|(i, f)| pass1_frame(store, i, f))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(OutgoingBatch {
        batch_id,
        frames,
        context: batch_context(store, session_id, batch_id)?,
        batch_end_ms,
    })
}

/// Frame `index` of a batch, annotated with its event's app and title.
fn pass1_frame(
    store: &Store,
    index: usize,
    (event_id, captured_at_ms, jpeg): (i64, Millis, Vec<u8>),
) -> Result<Pass1Frame, StoreError> {
    let (app, window): (Option<String>, Option<String>) = store
        .conn()
        .query_row(
            "SELECT app_id, title FROM events WHERE id = ?1",
            [event_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok((None, None)),
            other => Err(other),
        })?;
    Ok(Pass1Frame {
        index: u32::try_from(index).unwrap_or(u32::MAX),
        captured_at_ms,
        jpeg,
        app: app.unwrap_or_default(),
        window: window.unwrap_or_default(),
    })
}

/// Pass-1 context of `batch_id`: its 1-based number in the session, the
/// session start and the titles merged so far.
fn batch_context(
    store: &Store,
    session_id: i64,
    batch_id: i64,
) -> Result<BatchContext, StoreError> {
    let (number, session_start_ms): (i64, Millis) = store.conn().query_row(
        "SELECT (SELECT count(*) FROM batches WHERE session_id = ?1 AND id <= ?2),
                (SELECT started_at FROM sessions WHERE id = ?1)",
        rusqlite::params![session_id, batch_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(BatchContext {
        batch_number: u32::try_from(number).unwrap_or(u32::MAX),
        session_start_ms,
        previous_titles: session_tasks(store, session_id)?
            .into_iter()
            .map(|t| t.title)
            .collect(),
    })
}

impl Drop for FrameStore {
    /// Stops the open batch's window timer; dropping the `JoinSet` aborts
    /// the uploads. Nothing is spilled here: exit calls
    /// [`FrameStore::spill_all_on_exit`] first.
    fn drop(&mut self) {
        if let Some(timer) = self.open.as_mut().and_then(|o| o.timer.take()) {
            timer.abort();
        }
    }
}

impl FrameSink for FrameParts<'_> {
    fn accept(&mut self, frame: Frame) {
        if let Err(e) = self.frames.accept(self.store, frame) {
            tracing::error!(error = %e, code = "frame_not_stored", session_id = self.frames.session_id, "frame not stored");
        }
    }

    fn capture_error(&mut self, event_id: i64, error: &CaptureError) {
        self.frames.capture_error(event_id, error);
    }
}

mod recovery;

/// How far a session's batches have got (Studio: "Summarising · batch 3
/// of 7").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchProgress {
    /// Batches with a final result: `done`, `failed` or `failed_permanent`.
    pub resolved: usize,
    /// Every batch of the session, open and sending ones included.
    pub total: usize,
}

/// [`BatchProgress`] of `session_id` (zero of zero for an unknown session).
pub fn batch_progress(store: &Store, session_id: i64) -> Result<BatchProgress, StoreError> {
    let (resolved, total): (i64, i64) = store.conn().query_row(
        "SELECT COALESCE(SUM(state IN ('done', 'failed', 'failed_permanent')), 0), count(*)
         FROM batches WHERE session_id = ?1",
        [session_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(BatchProgress {
        resolved: usize::try_from(resolved).unwrap_or(0),
        total: usize::try_from(total).unwrap_or(0),
    })
}

pub use recovery::{LostFrames, RetryScope, lost_frames_on_launch, spilled_count};

#[cfg(test)]
mod tests;
