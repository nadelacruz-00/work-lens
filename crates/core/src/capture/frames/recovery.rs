//! Recovery of frames that left memory: retry of spilled batches, the 24 h
//! purge, Discard (all, or one hidden app's frames, R20), the header count
//! and launch recovery after a crash. Split out of the parent module; same
//! locking rules (callers hold the session mutex).

use chrono::FixedOffset;

use super::envelope::{self, FrameAad};
use super::{FrameNotice, FrameStore, LossReason, PENDING_SINCE_KEY, build_outgoing};
use crate::store::{Store, StoreError};
use crate::telemetry::counters;
use crate::time::Millis;

/// Which failed batches [`FrameStore::retry_spilled`] sends again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryScope {
    /// Batches in `failed` (transient failures, cap, exit, Stop).
    Failed,
    /// Also `failed_permanent` (the user's explicit Retry).
    FailedAndPermanent,
}

/// Frames lost in a crash, reported once at the next launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LostFrames {
    pub from_ms: Millis,
    pub to_ms: Millis,
    pub frames: usize,
}

impl LostFrames {
    /// `HH:MM - HH:MM` in `offset`.
    pub fn label(&self, offset: FixedOffset) -> String {
        crate::format::format_range(self.from_ms, self.to_ms, offset)
    }
}

impl FrameStore {
    /// Sends the spilled frames of failed batches again, decrypted straight
    /// from their blobs into the upload (spec: spilled frames never re-enter
    /// memory or the memory cap). The rows stay `spilled` until the upload
    /// succeeds; a failure leaves them spilled. Batches already in flight
    /// are skipped. Nothing is sent after Stop, without a frame key or while
    /// summarising is stopped; an envelope that fails to open is purged and
    /// reported as lost. Returns the batches sent.
    pub fn retry_spilled(&mut self, store: &Store, scope: RetryScope) -> Result<usize, StoreError> {
        self.retry_inner(store, scope, None)
    }

    fn retry_inner(
        &mut self,
        store: &Store,
        scope: RetryScope,
        only: Option<i64>,
    ) -> Result<usize, StoreError> {
        if self.closed {
            tracing::info!("queue closed: spilled frames not retried");
            return Ok(0);
        }
        if self.key.is_none() {
            tracing::warn!(
                code = "frame_key_missing",
                session_id = self.session_id,
                "frame key unavailable: spilled frames not retried"
            );
            return Ok(0);
        }
        if self.stopped {
            tracing::info!("summarising stopped: spilled frames not retried");
            return Ok(0);
        }
        let states = match scope {
            RetryScope::Failed => "('failed')",
            RetryScope::FailedAndPermanent => "('failed', 'failed_permanent')",
        };
        let batches: Vec<(i64, i64, Millis)> = store
            .conn()
            .prepare(&format!(
                "SELECT id, session_id, COALESCE(closed_at, opened_at) FROM batches
                 WHERE state IN {states}
                   AND (?1 IS NULL OR id = ?1)
                   AND EXISTS (SELECT 1 FROM frames WHERE batch_id = batches.id AND state = 'spilled')
                 ORDER BY id"
            ))?
            .query_map([only], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut sent = 0;
        for (batch_id, session_id, batch_end_ms) in batches {
            if self.in_flight.contains_key(&batch_id) {
                continue;
            }
            let rows: Vec<(i64, i64, Millis, Vec<u8>)> = store
                .conn()
                .prepare(
                    "SELECT id, event_id, captured_at, bytes_encrypted FROM frames
                     WHERE batch_id = ?1 AND state = 'spilled' AND bytes_encrypted IS NOT NULL
                     ORDER BY captured_at, id",
                )?
                .query_map([batch_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<Result<_, _>>()?;
            let Some(key) = self.key.as_ref() else {
                return Ok(sent);
            };
            let mut plain = Vec::with_capacity(rows.len());
            let mut unreadable = 0;
            for (id, event_id, captured_at_ms, blob) in rows {
                if self.discarded_events.contains(&event_id) {
                    // R20: a hidden app's frame is purged, never resent.
                    store.conn().execute(
                        "UPDATE frames SET state = 'purged', bytes_encrypted = NULL WHERE id = ?1",
                        [id],
                    )?;
                    counters().frames_purged.inc();
                    continue;
                }
                let aad = FrameAad {
                    frame_id: id,
                    event_id,
                    captured_at_ms,
                };
                match envelope::open(key, &aad, &blob) {
                    Ok(jpeg) => plain.push((event_id, captured_at_ms, jpeg)),
                    Err(e) => {
                        tracing::error!(
                            frame_id = id,
                            error = %e,
                            code = "envelope_unreadable", session_id = self.session_id, "spilled frame envelope does not open (other key or corrupt); purged"
                        );
                        unreadable += store.conn().execute(
                            "UPDATE frames SET state = 'purged', bytes_encrypted = NULL WHERE id = ?1",
                            [id],
                        )?;
                    }
                }
            }
            counters().frames_purged.add(unreadable as u64);
            if unreadable > 0 {
                self.notices.push(FrameNotice::FramesLost {
                    batch_id,
                    frames: unreadable,
                    reason: LossReason::UnreadableEnvelope,
                });
            }
            if plain.is_empty() {
                continue;
            }
            // Build first; mark `sending` only a batch that can be sent. On
            // an error the batch stays as it was and its frames stay
            // spilled.
            let prepared =
                build_outgoing(store, session_id, batch_id, plain.into_iter(), batch_end_ms)
                    .and_then(|outgoing| {
                        store.conn().execute(
                            "UPDATE batches SET state = 'sending', last_error = NULL WHERE id = ?1",
                            [batch_id],
                        )?;
                        Ok(outgoing)
                    });
            match prepared {
                Ok(outgoing) => {
                    self.dispatch(store, batch_id, Vec::new(), outgoing);
                    sent += 1;
                }
                Err(e) => {
                    tracing::error!(batch_id, error = %e, code = "retry_batch_failed", session_id = self.session_id, "spilled batch not retried");
                    self.note_disk_full(&e);
                    self.notices.push(FrameNotice::BatchError {
                        batch_id,
                        reason: format!("not retried: {e}"),
                    });
                }
            }
        }
        Ok(sent)
    }

    /// Sends one failed or permanently failed batch's spilled frames again
    /// (the user's Retry on that batch). Nothing happens for another state,
    /// an unknown batch or a batch without spilled frames. Returns 0 or 1.
    pub fn retry_batch(&mut self, store: &Store, batch_id: i64) -> Result<usize, StoreError> {
        self.retry_inner(store, RetryScope::FailedAndPermanent, Some(batch_id))
    }

    /// Purges one batch's spilled frames now (the user's Discard on that
    /// batch); other batches' frames stay. A batch whose send is in flight
    /// (`sending`, a Retry) keeps its frames: a failed send must still find
    /// them to spill again. Idempotent. Returns the frames actually purged.
    pub fn discard_batch(&mut self, store: &Store, batch_id: i64) -> Result<usize, StoreError> {
        let n = store.conn().execute(
            "UPDATE frames SET state = 'purged', bytes_encrypted = NULL
             WHERE batch_id = ?1 AND state = 'spilled'
               AND NOT EXISTS (SELECT 1 FROM batches WHERE id = ?1 AND state = 'sending')",
            [batch_id],
        )?;
        counters().frames_purged.add(n as u64);
        tracing::info!(
            batch_id,
            frames = n,
            "spilled frames of one batch discarded"
        );
        Ok(n)
    }

    /// Purges spilled bytes older than the retention (24 h): the rows become
    /// `purged` with no bytes. Returns the frames purged.
    pub fn purge_expired(&mut self, store: &Store) -> Result<usize, StoreError> {
        let cutoff = self.clock.now_ms() - self.config.spill_retention_ms;
        let n = store.conn().execute(
            "UPDATE frames SET state = 'purged', bytes_encrypted = NULL
             WHERE state = 'spilled' AND spilled_at <= ?1",
            [cutoff],
        )?;
        counters().frames_purged.add(n as u64);
        if n > 0 {
            tracing::info!(frames = n, "spilled frames purged after 24 h");
        }
        Ok(n)
    }

    /// Purges every spilled frame now (the user's Discard). Idempotent.
    pub fn discard_spilled(&mut self, store: &Store) -> Result<usize, StoreError> {
        let n = store.conn().execute(
            "UPDATE frames SET state = 'purged', bytes_encrypted = NULL WHERE state = 'spilled'",
            [],
        )?;
        counters().frames_purged.add(n as u64);
        tracing::info!(frames = n, "spilled frames discarded");
        Ok(n)
    }

    /// R20: the user hid these events' app after the fact, so their frames
    /// must not reach the LLM. Drops their unsent frames from the open
    /// batch and purges their spilled bytes (rows `purged`, bytes NULL), so
    /// neither a send nor a retry can include them; an open batch left
    /// empty is closed as `failed`. The event ids are remembered for the
    /// life of this store: any later spill (upload failure, Stop straggler,
    /// exit, memory cap) or retry purges their frames instead (no bytes,
    /// never resent). Uploads already in flight are not stopped: their
    /// request was built and may already be with the model, so one that
    /// succeeds is stored as usual. The set is not persisted: in-flight
    /// frames do not survive a restart and spilled ones are purged here.
    /// Returns the frames discarded now. Idempotent.
    pub fn discard_event_frames(
        &mut self,
        store: &Store,
        event_ids: &[i64],
    ) -> Result<usize, StoreError> {
        if event_ids.is_empty() {
            return Ok(0);
        }
        self.discarded_events.extend(event_ids.iter().copied());
        let unsent: Vec<i64> = self
            .open
            .iter()
            .flat_map(|o| o.frames.iter())
            .filter(|f| event_ids.contains(&f.event_id))
            .map(|f| f.id)
            .collect();
        let tx = store.conn().unchecked_transaction()?;
        let mut discarded = 0;
        for id in &unsent {
            discarded += tx.execute(
                "UPDATE frames SET state = 'purged', bytes_encrypted = NULL
                 WHERE id = ?1 AND state = 'captured'",
                [id],
            )?;
        }
        for event_id in event_ids {
            discarded += tx.execute(
                "UPDATE frames SET state = 'purged', bytes_encrypted = NULL
                 WHERE event_id = ?1 AND state = 'spilled'",
                [event_id],
            )?;
        }
        tx.commit()?;
        if let Some(open) = self.open.as_mut() {
            open.frames.retain(|f| !event_ids.contains(&f.event_id));
        }
        if self.open.as_ref().is_some_and(|o| o.frames.is_empty())
            && let Some(open) = self.open.take()
        {
            if let Some(timer) = open.timer {
                timer.abort();
            }
            self.fail_batch(store, open.id, "frames discarded: app hidden")?;
        }
        self.sync_pending_since(store)?;
        counters().frames_purged.add(discarded as u64);
        tracing::info!(frames = discarded, "frames of hidden events discarded");
        Ok(discarded)
    }
}

/// Frames waiting encrypted (the header's "N frames waiting encrypted").
pub fn spilled_count(store: &Store) -> Result<usize, StoreError> {
    let n: i64 = store.conn().query_row(
        "SELECT count(*) FROM frames WHERE state = 'spilled'",
        [],
        |r| r.get(0),
    )?;
    Ok(usize::try_from(n).unwrap_or(0))
}

/// At launch, before any session starts: recovers what the last run left
/// behind and reports the frames it lost from memory, once.
///
/// Always (one transaction): every `open`/`sending` batch becomes `failed`
/// (an interrupted upload or retry; a spilled batch is then retried again),
/// every `captured` row (bytes that were only in memory) becomes `purged`,
/// and [`PENDING_SINCE_KEY`] is cleared. Returns the lost range only when
/// there were `captured` rows: from the setting (the oldest frame only in
/// memory) or else the oldest such row, to the newest one. Call it before
/// the new session's [`FrameStore`] accepts a frame.
pub fn lost_frames_on_launch(store: &Store) -> Result<Option<LostFrames>, StoreError> {
    let tx = store.conn().unchecked_transaction()?;
    let since: Option<Millis> = tx
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [PENDING_SINCE_KEY],
            |r| r.get::<_, String>(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })?
        .and_then(|v| v.parse().ok());
    let (count, first, last): (i64, Option<Millis>, Option<Millis>) = tx.query_row(
        "SELECT count(*), min(captured_at), max(captured_at) FROM frames WHERE state = 'captured'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    tx.execute(
        "UPDATE frames SET state = 'purged' WHERE state = 'captured'",
        [],
    )?;
    let interrupted = tx.execute(
        "UPDATE batches SET state = 'failed', last_error = 'interrupted: the app exited before the batch finished'
         WHERE state IN ('open', 'sending')",
        [],
    )?;
    tx.execute("DELETE FROM settings WHERE key = ?1", [PENDING_SINCE_KEY])?;
    tx.commit()?;
    if interrupted > 0 {
        tracing::info!(
            batches = interrupted,
            "batches interrupted by the last exit marked failed"
        );
    }
    let lost = since
        .or(first)
        .filter(|_| count > 0)
        .map(|from_ms| LostFrames {
            from_ms,
            to_ms: last.map_or(from_ms, |l| l.max(from_ms)),
            frames: usize::try_from(count).unwrap_or(0),
        });
    if let Some(lost) = &lost {
        tracing::warn!(
            frames = lost.frames,
            code = "frames_lost_on_exit",
            "frames lost from memory when the app last exited"
        );
    }
    Ok(lost)
}
