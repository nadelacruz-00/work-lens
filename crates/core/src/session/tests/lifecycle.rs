//! R21: capture pause by reason, shutdown, and session ids on events.

use super::*;
use crate::capture::envelope::MAGIC;
use crate::capture::frames::{FrameNotice, RetryScope};
use crate::capture::policy::PauseReason;

#[tokio::test]
async fn capture_pause_reasons_survive_start_and_clear_one_by_one() {
    let h = harness();
    h.session.pause_capture(PauseReason::KeyMissing).await;
    h.session.start().await.unwrap();
    assert_eq!(
        h.session.status().await.capture_paused,
        vec![PauseReason::KeyMissing],
        "a reason set while idle survives the new recording's policy"
    );
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 0, "no capture while paused");

    h.session.pause_capture(PauseReason::SpendingCap).await;
    h.session.resume_capture(PauseReason::KeyMissing).await;
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 0, "still paused for the spending cap");
    assert_eq!(
        h.session.status().await.capture_paused,
        vec![PauseReason::SpendingCap]
    );

    h.session.resume_capture(PauseReason::SpendingCap).await;
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 1, "capture resumes at the next tick");
    assert!(h.session.status().await.capture_paused.is_empty());
    assert_eq!(
        h.keys.calls.load(Ordering::SeqCst),
        1,
        "only the keystore reason refetches the key"
    );
    assert_eq!(
        h.phase().await,
        Phase::Recording,
        "the user-visible phase never moved"
    );
}

#[tokio::test]
async fn resuming_keystore_locked_refreshes_the_frame_key() {
    let h = harness_with(Store::open_in_memory().unwrap(), |d| {
        d.frames.batch_frames = 1;
    });
    h.keys.available.store(false, Ordering::SeqCst);
    h.sender.failures.lock().unwrap().push_back(true);
    h.session.start().await.unwrap();
    h.session.pause_capture(PauseReason::KeystoreLocked).await;

    h.keys.available.store(true, Ordering::SeqCst);
    h.session.resume_capture(PauseReason::KeystoreLocked).await;
    assert_eq!(h.keys.calls.load(Ordering::SeqCst), 2);

    // The next failed batch is spilled encrypted with the fresh key.
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    let (state, bytes): (String, Option<Vec<u8>>) = h
        .session
        .with_store(|s| {
            s.conn()
                .query_row("SELECT state, bytes_encrypted FROM frames", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap()
        })
        .await;
    assert_eq!(state, "spilled");
    assert!(bytes.unwrap().starts_with(MAGIC), "an AES-GCM envelope");
}

#[tokio::test]
async fn shutdown_closes_open_rows_then_spills_every_frame_in_memory() {
    let h = harness();
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    h.session
        .on_browser(browser_ev(BrowserKind::Focus, "Docs", h.now()))
        .await
        .unwrap();
    h.advance(10 * SEC).await;
    assert!(h.timer.armed() > 0);

    let exit_at = h.now();
    assert_eq!(h.session.shutdown().await.unwrap(), 1, "one frame spilled");
    assert_eq!(
        h.i64("SELECT count(*) FROM events WHERE ended_at IS NULL")
            .await,
        0
    );
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM events WHERE ended_at = {exit_at}"
        ))
        .await,
        2,
        "the shell and the browser row end at exit"
    );
    assert_eq!(
        h.i64(
            "SELECT count(*) FROM frames WHERE state = 'spilled' AND bytes_encrypted IS NOT NULL"
        )
        .await,
        1
    );
    assert_eq!(h.session_row(1).await, ("idle".into(), None, Some(exit_at)));
    assert_eq!(h.phase().await, Phase::Idle);
    run_ready().await;
    assert_eq!(h.timer.armed(), 0, "no timer outlives the exit");
}

#[tokio::test]
async fn events_written_during_a_session_carry_its_id() {
    let h = harness();
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.session
        .on_browser(browser_ev(BrowserKind::Focus, "Docs", h.now()))
        .await
        .unwrap();
    h.session
        .on_session_signal(SessionSignal::Locked, h.now())
        .await
        .unwrap();
    h.session
        .on_session_signal(SessionSignal::Unlocked, h.now() + SEC)
        .await
        .unwrap();
    h.session
        .add_manual_task("Planning", 30, &day(), T0)
        .await
        .unwrap();
    assert_eq!(h.i64("SELECT count(*) FROM events").await, 4);
    assert_eq!(
        h.i64("SELECT count(*) FROM events WHERE session_id = 1")
            .await,
        4,
        "shell, browser, gap and manual rows"
    );

    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    h.session.stop_and_summarize(pass2(client)).await.unwrap();
    h.session
        .add_manual_task("Call", 15, &day(), T0)
        .await
        .unwrap();
    assert_eq!(
        h.i64("SELECT count(*) FROM events WHERE session_id IS NULL")
            .await,
        1,
        "outside a session a manual task has none"
    );
    h.session.start().await.unwrap();
    h.focus(win("term", "bash", 3, h.now())).await;
    assert_eq!(
        h.i64("SELECT session_id FROM events WHERE app_id = 'term'")
            .await,
        2
    );
}

// ---- M2: a locked keystore pauses capture and never drops a held key ----

/// `(state, envelope?)` of the only frame row.
async fn only_frame(h: &Harness) -> (String, bool) {
    h.session
        .with_store(|s| {
            s.conn()
                .query_row("SELECT state, bytes_encrypted FROM frames", [], |r| {
                    let bytes: Option<Vec<u8>> = r.get(1)?;
                    Ok((r.get(0)?, bytes.is_some_and(|b| b.starts_with(MAGIC))))
                })
                .unwrap()
        })
        .await
}

#[tokio::test]
async fn start_without_a_frame_key_pauses_capture_until_the_keystore_unlocks() {
    let h = harness();
    h.keys.available.store(false, Ordering::SeqCst);
    h.session.start().await.unwrap();
    assert_eq!(
        h.session.status().await.capture_paused,
        vec![PauseReason::KeystoreLocked]
    );
    assert_eq!(h.phase().await, Phase::Recording, "the phase is unchanged");
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 0, "no capture without a frame key");

    h.keys.available.store(true, Ordering::SeqCst);
    h.session.resume_capture(PauseReason::KeystoreLocked).await;
    assert!(h.session.status().await.capture_paused.is_empty());
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 1, "capture resumes at the next tick");
}

#[tokio::test]
async fn a_keystore_locked_at_stop_keeps_the_key_held_since_start() {
    let h = harness_with(Store::open_in_memory().unwrap(), |d| {
        d.frames.batch_frames = 2;
    });
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await; // one frame in the open batch
    h.keys.available.store(false, Ordering::SeqCst);
    // Stop sends the batch; it fails, and so does Stop's retry.
    h.sender.failures.lock().unwrap().extend([true, true]);
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    h.session.stop_and_summarize(pass2(client)).await.unwrap();
    assert_eq!(
        only_frame(&h).await,
        ("spilled".into(), true),
        "spilled encrypted with the key held since start, not dropped"
    );
}

#[tokio::test]
async fn resuming_keystore_locked_keeps_the_key_when_the_keystore_answers_none() {
    let h = harness_with(Store::open_in_memory().unwrap(), |d| {
        d.frames.batch_frames = 1;
    });
    h.session.start().await.unwrap();
    h.session.pause_capture(PauseReason::KeystoreLocked).await;
    h.keys.available.store(false, Ordering::SeqCst);
    h.session.resume_capture(PauseReason::KeystoreLocked).await;
    h.sender.failures.lock().unwrap().push_back(true);
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(only_frame(&h).await, ("spilled".into(), true));
}

// ---- M7: summarising stopped pauses capture; un-hide ----

#[tokio::test]
async fn summarising_stopped_pauses_capture_as_key_rejected_until_resumed() {
    let h = harness_with(Store::open_in_memory().unwrap(), |d| {
        d.frames.batch_frames = 1;
    });
    h.sender.stop_next.store(true, Ordering::SeqCst);
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(h.sender.sent(), vec![1]);
    assert_eq!(
        h.session.status().await.capture_paused,
        vec![PauseReason::KeyRejected]
    );
    assert!(
        h.session
            .take_notices()
            .await
            .iter()
            .any(|n| matches!(n, FrameNotice::SummarisingStopped { .. }))
    );
    h.advance(MIN).await;
    assert_eq!(
        h.capturer.calls(),
        1,
        "no capture while the key is rejected"
    );
    assert_eq!(
        h.session.retry_spilled(RetryScope::Failed).await.unwrap(),
        0,
        "no retry either"
    );

    // The user fixed the key.
    h.session.resume_capture(PauseReason::KeyRejected).await;
    assert!(h.session.status().await.capture_paused.is_empty());
    assert_eq!(
        h.session.retry_spilled(RetryScope::Failed).await.unwrap(),
        1
    );
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 2, "capture resumes");
}

#[tokio::test]
async fn unhiding_an_app_records_and_captures_it_again() {
    let h = harness();
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.session.hide_app("code", &day()).await.unwrap();
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 0);

    h.advance(MIN).await;
    h.session.unhide_app("code").await.unwrap();
    // The focused window is recorded again at once, as a visible row.
    let rows = h.shell_rows().await;
    let last = rows.last().unwrap();
    assert_eq!(
        (last.app_id.as_deref(), last.title.as_deref(), last.hidden),
        (Some("code"), Some("main.rs"), false)
    );
    assert_eq!(last.started_at, h.now());
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1, "captured again");
    // Rows hidden earlier stay hidden (their titles are gone).
    assert!(rows[0].hidden && rows[0].title.is_none());
    // Later focuses are no longer hidden.
    h.focus(win("code", "lib.rs", 1, h.now())).await;
    assert!(!h.shell_rows().await.last().unwrap().hidden);
    h.assert_privacy().await;
}

#[tokio::test]
async fn disk_full_pause_reason_round_trips() {
    let h = harness();
    assert_eq!(PauseReason::DiskFull.as_str(), "disk_full");
    h.session.pause_capture(PauseReason::DiskFull).await;
    h.session.pause_capture(PauseReason::SpendingCap).await;
    assert_eq!(
        h.session.status().await.capture_paused,
        vec![PauseReason::SpendingCap, PauseReason::DiskFull]
    );
    h.session.resume_capture(PauseReason::DiskFull).await;
    assert_eq!(
        h.session.status().await.capture_paused,
        vec![PauseReason::SpendingCap],
        "only disk_full is cleared"
    );
    assert_eq!(h.keys.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn memory_frames_counts_the_frames_held_until_they_spill() {
    let h = harness_with(Store::open_in_memory().unwrap(), |d| {
        d.frames.batch_frames = 2;
    });
    assert_eq!(h.session.memory_frames().await, 0);
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await; // one frame in the open batch
    assert_eq!(h.session.memory_frames().await, 1);
    assert_eq!(h.session.shutdown().await.unwrap(), 1);
    assert_eq!(h.session.memory_frames().await, 0, "spilled at exit");
}
