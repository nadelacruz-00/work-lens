//! The SESSION state machine: valid and invalid transitions, the sessions
//! row (R4), timed pause and automatic (lock/idle/sleep) pauses.

use super::*;

fn rejected(r: Result<impl std::fmt::Debug, SessionError>) -> (Phase, Command) {
    match r {
        Err(SessionError::InvalidTransition { from, command }) => (from, command),
        other => panic!("expected InvalidTransition, got {other:?}"),
    }
}

#[tokio::test]
async fn every_valid_transition_moves_the_phase_and_the_sessions_row() {
    let h = harness();
    let client = Arc::new(FakeLlmClient::new());
    assert_eq!(
        h.session.status().await,
        SessionStatus {
            phase: Phase::Idle,
            session_id: None,
            paused_until_ms: None,
            away: None,
            capture_paused: Vec::new(),
        }
    );

    // idle → recording
    h.session.start().await.unwrap();
    let status = h.session.status().await;
    assert_eq!(status.phase, Phase::Recording);
    let first = status.session_id.expect("a sessions row");
    assert_eq!(h.session_row(first).await, ("recording".into(), None, None));
    assert_eq!(
        h.i64(&format!(
            "SELECT started_at FROM sessions WHERE id = {first}"
        ))
        .await,
        T0
    );

    // recording → paused (user pause, R4)
    h.advance(MIN).await;
    h.session.pause(None).await.unwrap();
    assert_eq!(h.phase().await, Phase::Paused);
    assert_eq!(
        h.session_row(first).await,
        ("paused".into(), Some("user".into()), None)
    );

    // paused → recording
    h.session.resume().await.unwrap();
    assert_eq!(h.phase().await, Phase::Recording);
    assert_eq!(h.session_row(first).await, ("recording".into(), None, None));

    // recording → summarizing → idle
    h.advance(MIN).await;
    let stop_at = h.now();
    let outcome = h.session.stop_and_summarize(pass2(client.clone())).await;
    assert!(matches!(outcome, Ok(SummaryOutcome::NothingRecorded)));
    assert_eq!(h.phase().await, Phase::Idle);
    assert_eq!(
        h.session_row(first).await,
        ("idle".into(), None, Some(stop_at))
    );

    // idle → recording again (a new sessions row), then paused → stop.
    h.session.start().await.unwrap();
    let second = h.session.status().await.session_id.unwrap();
    assert_ne!(second, first);
    h.session.pause(Some(h.now() + 10 * MIN)).await.unwrap();
    assert_eq!(
        h.session_row(second).await,
        ("paused".into(), Some("user_until".into()), None)
    );
    h.session
        .stop_and_summarize(pass2(client.clone()))
        .await
        .unwrap();
    assert_eq!(h.phase().await, Phase::Idle);
    assert_eq!(h.session_row(second).await.0, "idle");
    assert_eq!(h.session.status().await.paused_until_ms, None);
}

#[tokio::test]
async fn pause_or_stop_from_idle_is_rejected() {
    // That rejections are logged is checked in tests/session_log.rs, a
    // binary of its own: a scoped subscriber races tracing's callsite
    // cache when other tests run in parallel threads.
    let h = harness();
    let client = Arc::new(FakeLlmClient::new());

    assert_eq!(
        rejected(h.session.pause(None).await),
        (Phase::Idle, Command::Pause)
    );
    assert_eq!(
        rejected(h.session.stop_and_summarize(pass2(client.clone())).await),
        (Phase::Idle, Command::StopAndSummarize)
    );
    assert_eq!(
        rejected(h.session.resume().await),
        (Phase::Idle, Command::Resume)
    );
    assert_eq!(h.phase().await, Phase::Idle);
    assert_eq!(h.i64("SELECT count(*) FROM sessions").await, 0);
    assert!(client.requests().is_empty());

    // The other invalid commands.
    h.session.start().await.unwrap();
    assert_eq!(
        rejected(h.session.start().await),
        (Phase::Recording, Command::Start)
    );
    assert_eq!(
        rejected(h.session.resume().await),
        (Phase::Recording, Command::Resume)
    );
    h.session.pause(None).await.unwrap();
    assert_eq!(
        rejected(h.session.pause(None).await),
        (Phase::Paused, Command::Pause)
    );
    assert_eq!(
        rejected(h.session.start().await),
        (Phase::Paused, Command::Start)
    );
    assert_eq!(h.phase().await, Phase::Paused);
}

#[tokio::test]
async fn start_while_summarizing_is_rejected() {
    let h = harness();
    let hold = Arc::new(Semaphore::new(0));
    *h.sender.hold.lock().unwrap() = Some(hold.clone());
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));

    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(2 * SEC).await; // settle capture: one frame in the open batch
    h.advance(MIN).await;

    let session = h.session.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(pass2(client)).await });
    run_ready().await;
    assert_eq!(h.phase().await, Phase::Summarizing);
    assert_eq!(
        h.session_row(1).await.0,
        "summarizing",
        "the sessions row tracks the phase"
    );
    assert_eq!(
        rejected(h.session.start().await),
        (Phase::Summarizing, Command::Start)
    );
    assert_eq!(
        rejected(h.session.pause(None).await),
        (Phase::Summarizing, Command::Pause)
    );
    assert_eq!(
        rejected(
            h.session
                .stop_and_summarize(pass2(Arc::new(FakeLlmClient::new())))
                .await
        ),
        (Phase::Summarizing, Command::StopAndSummarize)
    );

    hold.add_permits(1);
    stop.await.unwrap().unwrap();
    assert_eq!(h.phase().await, Phase::Idle);
}

#[tokio::test]
async fn a_timed_pause_resumes_at_until_ms() {
    let h = harness();
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    let until = T0 + 10 * MIN;
    h.session.pause(Some(until)).await.unwrap();
    assert_eq!(h.session.status().await.paused_until_ms, Some(until));

    h.advance(10 * MIN - 1).await;
    assert_eq!(h.phase().await, Phase::Paused, "not yet");
    h.advance(1).await;
    let status = h.session.status().await;
    assert_eq!(status.phase, Phase::Recording, "resumed by the timer");
    assert_eq!(status.paused_until_ms, None);
    assert_eq!(h.session_row(1).await, ("recording".into(), None, None));
    // The focused window is recorded again from the resume instant.
    let open: Vec<Row> = h
        .shell_rows()
        .await
        .into_iter()
        .filter(|r| r.ended_at.is_none())
        .collect();
    assert_eq!(open.len(), 1);
    assert_eq!(
        (open[0].app_id.as_deref(), open[0].started_at),
        (Some("code"), until)
    );

    // A timer from an earlier pause never resumes a later one.
    h.session.pause(Some(h.now() + MIN)).await.unwrap();
    h.session.resume().await.unwrap();
    h.session.pause(None).await.unwrap();
    h.advance(5 * MIN).await;
    assert_eq!(
        h.phase().await,
        Phase::Paused,
        "the old pause timer is gone"
    );
}

#[tokio::test]
async fn lock_idle_and_sleep_are_recorded_without_changing_the_phase() {
    let h = harness();
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;

    h.session
        .on_session_signal(SessionSignal::Locked, T0 + MIN)
        .await
        .unwrap();
    let status = h.session.status().await;
    assert_eq!(
        status.phase,
        Phase::Recording,
        "user-visible state unchanged"
    );
    assert_eq!(status.away, Some(AwayReason::Locked));
    assert_eq!(h.session_row(1).await, ("recording".into(), None, None));
    assert_eq!(
        h.text("SELECT afk_reason FROM events WHERE afk = 1 AND ended_at IS NULL")
            .await
            .as_deref(),
        Some("locked")
    );

    // Active on the lock screen does not end a locked gap (R13).
    h.session
        .on_session_signal(SessionSignal::Active, T0 + 2 * MIN)
        .await
        .unwrap();
    assert_eq!(h.session.status().await.away, Some(AwayReason::Locked));
    h.session
        .on_session_signal(SessionSignal::Unlocked, T0 + 3 * MIN)
        .await
        .unwrap();
    assert_eq!(h.session.status().await.away, None);

    h.session
        .on_session_signal(SessionSignal::Idle, T0 + 4 * MIN)
        .await
        .unwrap();
    assert_eq!(h.session.status().await.away, Some(AwayReason::Idle));
    h.session
        .on_session_signal(SessionSignal::Sleep, T0 + 5 * MIN)
        .await
        .unwrap();
    assert_eq!(
        h.session.status().await.away,
        Some(AwayReason::Sleep),
        "a stronger cause upgrades the reason"
    );
    h.session
        .on_session_signal(SessionSignal::Wake, T0 + 6 * MIN)
        .await
        .unwrap();
    let status = h.session.status().await;
    assert_eq!((status.phase, status.away), (Phase::Recording, None));
    assert_eq!(h.session_row(1).await, ("recording".into(), None, None));
}

// Fix round 1: atomic transitions, check() before the keystore.

async fn exec(h: &Harness, sql: &str) {
    h.session
        .with_store(|s| s.conn().execute_batch(sql).unwrap())
        .await;
}

#[tokio::test]
async fn a_failed_start_leaves_no_sessions_row_and_stays_idle() {
    let old = T0 - 2 * 86_400_000;
    let store = Store::open_in_memory().unwrap();
    store
        .conn()
        .execute_batch(&format!(
            "INSERT INTO events(id, source, app_id, started_at, ended_at)
               VALUES (1, 'shell', 'code', {old}, {old} + 1000);
             INSERT INTO frames(event_id, captured_at, dhash, state, spilled_at, bytes_encrypted)
               VALUES (1, {old}, 0, 'spilled', {old}, x'00');
             CREATE TRIGGER no_purge BEFORE UPDATE OF state ON frames
               WHEN NEW.state = 'purged' BEGIN SELECT RAISE(ABORT, 'injected'); END;"
        ))
        .unwrap();
    let h = harness_with(store, |_| {});

    // Start purges spills older than 24 h; the injected failure aborts it.
    assert!(matches!(
        h.session.start().await,
        Err(SessionError::Store(_))
    ));
    let status = h.session.status().await;
    assert_eq!((status.phase, status.session_id), (Phase::Idle, None));
    assert_eq!(
        h.i64("SELECT count(*) FROM sessions").await,
        0,
        "no row without the phase"
    );

    exec(&h, "DROP TRIGGER no_purge;").await;
    h.session.start().await.unwrap();
    assert_eq!(h.phase().await, Phase::Recording);
    assert_eq!(h.i64("SELECT count(*) FROM sessions").await, 1);
}

#[tokio::test]
async fn a_failed_pause_leaves_the_recording_as_it_was() {
    let h = harness();
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;

    // Closing the open row fails.
    exec(
        &h,
        "CREATE TRIGGER no_close BEFORE UPDATE OF ended_at ON events
           BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .await;
    assert!(h.session.pause(None).await.is_err());
    assert_eq!(h.phase().await, Phase::Recording);
    assert_eq!(h.session_row(1).await, ("recording".into(), None, None));
    assert_eq!(
        h.i64("SELECT count(*) FROM events WHERE ended_at IS NULL")
            .await,
        1
    );
    exec(&h, "DROP TRIGGER no_close;").await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1, "capture carries on");

    // Writing the sessions row fails.
    exec(
        &h,
        "CREATE TRIGGER no_pause BEFORE UPDATE OF state ON sessions
           WHEN NEW.state = 'paused' BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .await;
    assert!(h.session.pause(None).await.is_err());
    assert_eq!(h.phase().await, Phase::Recording);
    assert_eq!(h.session_row(1).await, ("recording".into(), None, None));
    assert_eq!(
        h.i64("SELECT count(*) FROM events WHERE ended_at IS NULL")
            .await,
        1,
        "the focused window is still recorded"
    );
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 2, "and still captured");
}

#[tokio::test]
async fn a_rejected_start_or_stop_never_waits_for_the_keystore() {
    let h = harness();
    let hold = Arc::new(Semaphore::new(0));
    *h.keys.hold.lock().unwrap() = Some(hold.clone());
    let quick = std::time::Duration::from_millis(50);

    let stop = tokio::time::timeout(
        quick,
        h.session
            .stop_and_summarize(pass2(Arc::new(FakeLlmClient::new()))),
    )
    .await
    .expect("rejected without awaiting the keystore");
    assert_eq!(rejected(stop), (Phase::Idle, Command::StopAndSummarize));
    assert_eq!(h.keys.calls.load(Ordering::SeqCst), 0);

    hold.add_permits(1);
    h.session.start().await.unwrap();
    assert_eq!(h.keys.calls.load(Ordering::SeqCst), 1);
    let again = tokio::time::timeout(quick, h.session.start())
        .await
        .expect("rejected without awaiting the keystore");
    assert_eq!(rejected(again), (Phase::Recording, Command::Start));
    assert_eq!(h.keys.calls.load(Ordering::SeqCst), 1);
}

// ---- M3: a timed pause is over at once after a suspend ----

/// Pause until T0 + 60 min, then the laptop sleeps from T0 + 10 min to
/// T0 + 80 min. The timer runs on a monotonic clock that stood still, so it
/// has not fired yet (the fake clock moves without firing timers).
async fn suspended_past_the_pause() -> Harness {
    let h = harness();
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.session.pause(Some(T0 + 60 * MIN)).await.unwrap();
    h.advance(10 * MIN).await;
    h.session
        .on_session_signal(SessionSignal::Sleep, h.now())
        .await
        .unwrap();
    h.timer.clock().set_ms(T0 + 80 * MIN);
    h
}

#[tokio::test]
async fn wake_after_the_pause_ended_resumes_at_once() {
    let h = suspended_past_the_pause().await;
    h.session
        .on_session_signal(SessionSignal::Wake, h.now())
        .await
        .unwrap();
    assert_eq!(h.phase().await, Phase::Recording);
    assert_eq!(h.session.status().await.paused_until_ms, None);
    let rows = h.shell_rows().await;
    let last = rows.last().unwrap();
    assert_eq!(
        (last.app_id.as_deref(), last.started_at),
        (Some("code"), T0 + 80 * MIN),
        "the last focus is replayed at the wake"
    );
}

#[tokio::test]
async fn unlock_after_the_pause_ended_resumes_at_once() {
    let h = suspended_past_the_pause().await;
    h.session
        .on_session_signal(SessionSignal::Unlocked, h.now())
        .await
        .unwrap();
    assert_eq!(h.phase().await, Phase::Recording);
}

#[tokio::test]
async fn status_after_the_pause_ended_resumes_at_once() {
    let h = suspended_past_the_pause().await;
    let status = h.session.status().await;
    assert_eq!(status.phase, Phase::Recording);
    assert_eq!(status.paused_until_ms, None);
}

#[tokio::test]
async fn wake_before_the_pause_ends_keeps_it() {
    let h = harness();
    h.session.start().await.unwrap();
    h.session.pause(Some(T0 + 60 * MIN)).await.unwrap();
    h.timer.clock().set_ms(T0 + 59 * MIN);
    h.session
        .on_session_signal(SessionSignal::Wake, h.now())
        .await
        .unwrap();
    assert_eq!(h.phase().await, Phase::Paused);
    assert_eq!(h.session.status().await.phase, Phase::Paused);
}

// ---- the phase watch (S6 resyncs browser hosts on Paused → Recording) ----

#[tokio::test]
async fn the_phase_watch_sees_a_timed_pause_end_by_its_timer() {
    let h = harness();
    let mut rx = h.session.watch_phase();
    assert_eq!(*rx.borrow_and_update(), Phase::Idle);
    h.session.start().await.unwrap();
    assert_eq!(rx.has_changed().ok(), Some(true), "start is sent");
    assert_eq!(*rx.borrow_and_update(), Phase::Recording);
    h.session.pause(Some(T0 + 10 * MIN)).await.unwrap();
    assert_eq!(*rx.borrow_and_update(), Phase::Paused);
    h.advance(10 * MIN - 1).await;
    assert_eq!(rx.has_changed().ok(), Some(false), "not yet");
    h.advance(1).await;
    assert_eq!(
        rx.has_changed().ok(),
        Some(true),
        "the timer's resume is sent"
    );
    assert_eq!(*rx.borrow_and_update(), Phase::Recording);
}

#[tokio::test]
async fn the_phase_watch_sees_a_late_timed_pause_end_found_by_status() {
    let h = harness();
    let mut rx = h.session.watch_phase();
    h.session.start().await.unwrap();
    h.session.pause(Some(T0 + 10 * MIN)).await.unwrap();
    assert_eq!(*rx.borrow_and_update(), Phase::Paused);
    // Past the end without the timer firing (as across a suspend).
    h.timer.clock().set_ms(T0 + 30 * MIN);
    assert_eq!(h.session.status().await.phase, Phase::Recording);
    assert_eq!(rx.has_changed().ok(), Some(true));
    assert_eq!(*rx.borrow_and_update(), Phase::Recording);
    // Stop & Summarize: summarizing, then idle.
    h.session
        .stop_and_summarize(pass2(Arc::new(FakeLlmClient::new())))
        .await
        .unwrap();
    assert_eq!(*rx.borrow_and_update(), Phase::Idle);
}
