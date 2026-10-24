//! Spilled frames from the session (S4 final review I3): retry, discard and
//! count in any phase but summarizing, including while idle.

use super::*;
use crate::capture::envelope::{self, FrameAad};
use crate::capture::frames::RetryScope;

/// Recording with one frame per batch whose uploads fail `failures` times.
async fn one_frame_batches(failures: usize) -> Harness {
    let h = harness_with(Store::open_in_memory().unwrap(), |d| {
        d.frames.batch_frames = 1;
    });
    h.sender
        .failures
        .lock()
        .unwrap()
        .extend(std::iter::repeat_n(true, failures));
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(h.sender.sent(), vec![1]);
    h
}

#[tokio::test]
async fn spills_left_by_stop_are_retried_while_idle() {
    // The upload fails, and so does Stop's own retry.
    let h = one_frame_batches(2).await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    h.session.stop_and_summarize(pass2(client)).await.unwrap();
    assert_eq!(h.phase().await, Phase::Idle);
    assert_eq!(h.sender.sent(), vec![1, 1]);
    assert_eq!(h.session.spilled_count().await.unwrap(), 1);

    // Network back (S6's trigger): retried from the idle session.
    assert_eq!(
        h.session.retry_spilled(RetryScope::Failed).await.unwrap(),
        1
    );
    run_ready().await;
    assert_eq!(h.sender.sent(), vec![1, 1, 1]);
    assert_eq!(h.session.spilled_count().await.unwrap(), 0);
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("done")
    );
    assert_eq!(
        h.text("SELECT title FROM tasks").await.as_deref(),
        Some(PASS1_TITLE),
        "the session's tasks gain the batch's result"
    );
}

/// A store where an earlier run left batch 1 failed with one spilled frame
/// (sealed with the fake keystore's key).
fn store_with_a_spill(batch_state: &str) -> Store {
    let store = Store::open_in_memory().unwrap();
    let at = T0 - 60 * MIN;
    store
        .conn()
        .execute_batch(&format!(
            "INSERT INTO sessions(id, started_at, ended_at, state) VALUES (1, {at}, {at} + 60000, 'idle');
             INSERT INTO events(id, source, app_id, title, started_at, ended_at, session_id)
               VALUES (1, 'shell', 'code', 'main.rs', {at}, {at} + 60000, 1);
             INSERT INTO batches(id, session_id, state, opened_at, closed_at)
               VALUES (1, 1, '{batch_state}', {at}, {at} + 60000);"
        ))
        .unwrap();
    let key = FrameKey::from_secret(&Secret::new([7u8; 32]));
    let aad = FrameAad {
        frame_id: 1,
        event_id: 1,
        captured_at_ms: at,
    };
    let blob = envelope::seal(&key, &aad, &plain()).unwrap();
    store
        .conn()
        .execute(
            "INSERT INTO frames(id, event_id, batch_id, captured_at, dhash, state, spilled_at, bytes_encrypted)
             VALUES (1, 1, 1, ?1, 0, 'spilled', ?2, ?3)",
            rusqlite::params![at, T0 - 30 * MIN, blob],
        )
        .unwrap();
    store
}

#[tokio::test]
async fn spills_from_an_earlier_run_are_retried_before_the_first_start() {
    let h = harness_with(store_with_a_spill("failed"), |_| {});
    assert_eq!(h.phase().await, Phase::Idle);
    assert_eq!(h.session.spilled_count().await.unwrap(), 1);
    assert_eq!(
        h.session.retry_spilled(RetryScope::Failed).await.unwrap(),
        1
    );
    run_ready().await;
    assert_eq!(h.sender.sent(), vec![1]);
    assert_eq!(h.session.spilled_count().await.unwrap(), 0);
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("done")
    );
    assert!(h.session.take_notices().await.is_empty());
}

#[tokio::test]
async fn the_users_retry_also_sends_permanent_failures() {
    let h = harness_with(store_with_a_spill("failed_permanent"), |_| {});
    assert_eq!(
        h.session.retry_spilled(RetryScope::Failed).await.unwrap(),
        0,
        "automatic retries leave permanent failures alone"
    );
    assert_eq!(
        h.session
            .retry_spilled(RetryScope::FailedAndPermanent)
            .await
            .unwrap(),
        1
    );
    run_ready().await;
    assert_eq!(h.session.spilled_count().await.unwrap(), 0);
}

#[tokio::test]
async fn start_retries_spills_from_an_earlier_run() {
    let h = harness_with(store_with_a_spill("failed"), |_| {});
    h.session.start().await.unwrap();
    run_ready().await;
    assert_eq!(h.sender.sent(), vec![1], "retried at start");
    assert_eq!(h.session.spilled_count().await.unwrap(), 0);
}

#[tokio::test]
async fn discard_purges_every_spill_and_the_count_follows() {
    let h = harness_with(store_with_a_spill("failed"), |_| {});
    assert_eq!(h.session.spilled_count().await.unwrap(), 1);
    assert_eq!(h.session.discard_spilled().await.unwrap(), 1);
    assert_eq!(h.session.spilled_count().await.unwrap(), 0);
    assert_eq!(
        h.i64("SELECT count(*) FROM frames WHERE state = 'purged' AND bytes_encrypted IS NULL")
            .await,
        1
    );
    assert_eq!(
        h.session.retry_spilled(RetryScope::Failed).await.unwrap(),
        0
    );
    assert!(h.sender.sent().is_empty());
}

#[tokio::test]
async fn retry_and_discard_are_refused_while_summarizing() {
    let h = one_frame_batches(0).await;
    let hold = Arc::new(Semaphore::new(0));
    *h.sender.hold.lock().unwrap() = Some(hold.clone());
    h.focus(win("code", "lib.rs", 2, h.now())).await;
    h.advance(1_500).await; // batch 2 is in flight, held
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let session = h.session.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(pass2(client)).await });
    run_ready().await;
    assert_eq!(h.phase().await, Phase::Summarizing);
    assert!(matches!(
        h.session.retry_spilled(RetryScope::Failed).await,
        Err(SessionError::InvalidTransition {
            from: Phase::Summarizing,
            command: Command::RetrySpilled
        })
    ));
    assert!(matches!(
        h.session.discard_spilled().await,
        Err(SessionError::InvalidTransition {
            from: Phase::Summarizing,
            command: Command::DiscardSpilled
        })
    ));
    assert_eq!(h.session.spilled_count().await.unwrap(), 0, "count works");
    hold.add_permits(1);
    stop.await.unwrap().unwrap();
}

#[tokio::test]
async fn spills_are_retried_once_the_keystore_unlocks() {
    let h = harness_with(store_with_a_spill("failed"), |_| {});
    h.keys.available.store(false, Ordering::SeqCst);
    assert_eq!(
        h.session.retry_spilled(RetryScope::Failed).await.unwrap(),
        0,
        "no key: nothing sent"
    );
    assert!(h.sender.sent().is_empty());
    h.keys.available.store(true, Ordering::SeqCst);
    h.session
        .resume_capture(crate::capture::policy::PauseReason::KeystoreLocked)
        .await;
    run_ready().await;
    assert_eq!(h.sender.sent(), vec![1], "retried once the key is back");
    assert_eq!(h.session.spilled_count().await.unwrap(), 0);
}
