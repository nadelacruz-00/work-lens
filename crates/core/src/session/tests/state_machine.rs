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
async fn pause_or_stop_from_idle_is_rejected_and_logged() {
    let logs = LogBuffer::default();
    let _guard = logs.install();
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

    let text = logs.text();
    assert!(
        text.contains("session command rejected")
            && text.contains("command=\"pause\"")
            && text.contains("command=\"stop_and_summarize\"")
            && text.contains("from=\"idle\""),
        "rejections are logged: {text}"
    );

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
