//! Every input through the gate into the log, the policy and the frame
//! store (gate.rs "Driving the gate" and the Task 6 obligations).

use super::*;
use crate::capture::frames::FrameNotice;
use crate::events::OWN_APP_ID;

/// Recording, with the browser helper connected.
async fn recording() -> Harness {
    let h = harness();
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    h
}

/// A firefox focus at T0 resolved to Allow by a Work focus event at
/// T0 + 150 ms that arrives at T0 + 200 ms. Returns the shell row id.
async fn allowed_firefox(h: &Harness) -> i64 {
    h.focus(firefox("Docs", 2, T0)).await;
    h.advance(200).await;
    let out = h
        .session
        .on_browser(browser_ev(BrowserKind::Focus, "Docs", T0 + 150))
        .await
        .unwrap();
    assert!(
        matches!(out, Some(BrowserOutcome::Stored { for_gate: true, .. })),
        "{out:?}"
    );
    run_ready().await;
    let shell = h.shell_rows().await;
    let row = shell.last().expect("the allowed row");
    assert_eq!(row.app_id.as_deref(), Some("firefox"));
    assert!(!row.hidden);
    row.id
}

fn row(rows: &[Row], id: i64) -> Row {
    rows.iter().find(|r| r.id == id).cloned().unwrap()
}

#[tokio::test]
async fn an_allowed_focus_writes_its_row_and_captures_after_the_settle() {
    let h = recording().await;
    h.focus(win("code", "main.rs", 1, T0)).await;
    let rows = h.shell_rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].app_id.as_deref(), rows[0].title.as_deref()),
        (Some("code"), Some("main.rs"))
    );
    h.advance(1_499).await;
    assert_eq!(h.capturer.calls(), 0);
    h.advance(1).await;
    assert_eq!(h.capturer.calls(), 1, "settle capture at 1.5 s");
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM frames WHERE event_id = {} AND state = 'captured'",
            rows[0].id
        ))
        .await,
        1
    );
}

#[tokio::test]
async fn classless_and_own_windows_are_denied_by_the_gate_and_never_captured() {
    let h = recording().await;
    // A focused window without a class: EventLog alone would store it as
    // a visible "unknown" row; the gate denies it.
    h.focus(ShellFocus {
        wm_class: None,
        title: Some("Bank statement".into()),
        window_id: Some(9),
        hidden: false,
        hidden_reason: None,
        ts_ms: T0,
    })
    .await;
    h.advance(5 * SEC).await;
    h.focus(win(OWN_APP_ID, "WorkLens", 10, h.now())).await;
    h.advance(5 * SEC).await;
    let rows = h.shell_rows().await;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|r| r.hidden && r.title.is_none() && r.app_id.is_none())
    );
    assert_eq!(rows[0].hidden_reason.as_deref(), Some("no_work_signal"));
    assert_eq!(rows[1].hidden_reason.as_deref(), Some("self"));
    assert_eq!(h.capturer.calls(), 0, "never captured");
    h.assert_privacy().await;
}

#[tokio::test]
async fn a_waiting_browser_focus_writes_nothing_and_is_denied_at_until_ms() {
    let h = recording().await;
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(SEC).await;
    assert_eq!(h.timer.armed(), 1, "code's settle timer");

    h.focus(firefox("Bank", 2, T0 + SEC)).await;
    let rows = h.shell_rows().await;
    assert_eq!(rows.len(), 1, "Wait writes nothing yet");
    assert_eq!(rows[0].ended_at, None, "the previous row stays open");
    assert_eq!(
        h.timer.armed(),
        1,
        "the previous event's settle timer stopped; only the wait timer is armed"
    );

    h.advance(499).await;
    assert_eq!(h.shell_rows().await.len(), 1);
    h.advance(1).await;
    let rows = h.shell_rows().await;
    assert_eq!(rows.len(), 2, "decided again at until_ms");
    assert_eq!(rows[0].ended_at, Some(T0 + SEC));
    assert_eq!(
        (
            rows[1].started_at,
            rows[1].hidden,
            rows[1].hidden_reason.as_deref()
        ),
        (T0 + SEC, true, Some("no_work_signal")),
        "the row keeps the focus timestamp"
    );
    h.advance(2 * MIN).await;
    assert_eq!(h.capturer.calls(), 0);
    h.assert_privacy().await;
}

#[tokio::test]
async fn a_browser_event_resolves_the_wait_and_the_row_keeps_the_focus_ts() {
    let h = recording().await;
    let id = allowed_firefox(&h).await;
    let rows = h.rows().await;
    let shell = row(&rows, id);
    assert_eq!(shell.started_at, T0, "dated at the focus, not the event");
    assert_eq!(shell.title.as_deref(), Some("Docs — Mozilla Firefox"));
    assert_eq!(
        rows.iter().filter(|r| r.source == "browser").count(),
        1,
        "the browser event is stored"
    );
    assert_eq!(
        h.timer.armed(),
        1,
        "the wait timer is gone; the settle is armed"
    );
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
}

#[tokio::test]
async fn capture_period_set_before_start_applies_to_that_start() {
    let h = harness();
    h.session.set_capture_period_ms(120_000).await;
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1, "settle capture");
    h.advance(90 * SEC).await;
    assert_eq!(h.capturer.calls(), 1, "not at the 60 s default");
    h.advance(31 * SEC).await;
    assert_eq!(h.capturer.calls(), 2, "periodic at 120 s");
}

#[tokio::test]
async fn capture_period_set_while_recording_waits_for_the_next_start() {
    let h = harness();
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.session.set_capture_period_ms(300_000).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
    h.advance(61 * SEC).await;
    assert_eq!(h.capturer.calls(), 2, "the running recording keeps 60 s");
}

#[tokio::test]
async fn a_blur_before_the_first_capture_hides_the_row_and_cancels_the_settle() {
    let h = recording().await;
    let id = allowed_firefox(&h).await;
    h.advance(500).await;
    h.session
        .on_browser(browser_ev(BrowserKind::Blur, "", h.now()))
        .await
        .unwrap();
    run_ready().await;
    let shell = row(&h.rows().await, id);
    assert!(shell.hidden);
    assert_eq!(shell.hidden_reason.as_deref(), Some("no_work_signal"));
    assert_eq!((shell.title, shell.app_id), (None, None));
    h.advance(5 * SEC).await;
    assert_eq!(h.capturer.calls(), 0, "the settle capture was cancelled");
    h.assert_privacy().await;
}

#[tokio::test]
async fn a_blur_after_the_first_capture_stops_periodic_capture() {
    let h = recording().await;
    let id = allowed_firefox(&h).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
    h.session
        .on_browser(browser_ev(BrowserKind::Blur, "", h.now()))
        .await
        .unwrap();
    h.advance(3 * MIN).await;
    assert_eq!(h.capturer.calls(), 1, "no periodic capture after the blur");
    assert!(!row(&h.rows().await, id).hidden, "a captured row stays");
}

#[tokio::test]
async fn a_revoked_earlier_row_is_hidden() {
    let h = recording().await;
    let docs = allowed_firefox(&h).await;
    h.advance(300).await;
    // Focus moves on before the firefox window was captured ...
    h.focus(win("code", "main.rs", 1, h.now())).await;
    h.advance(100).await;
    // ... and the allowing profile's blur shows the event was not its own.
    h.session
        .on_browser(browser_ev(BrowserKind::Blur, "", h.now()))
        .await
        .unwrap();
    run_ready().await;
    let rows = h.rows().await;
    let revoked = row(&rows, docs);
    assert!(revoked.hidden && revoked.title.is_none());
    assert_eq!(revoked.hidden_reason.as_deref(), Some("no_work_signal"));
    let code = rows.iter().find(|r| r.app_id.as_deref() == Some("code"));
    assert!(code.is_some_and(|r| !r.hidden), "the current row is kept");
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1, "code is still captured");
    h.assert_privacy().await;
}

#[tokio::test]
async fn a_helper_disconnect_hides_an_uncaptured_allow_as_helper_offline() {
    let h = recording().await;
    let id = allowed_firefox(&h).await;
    h.session.set_helper_connected(false).await.unwrap();
    run_ready().await;
    let shell = row(&h.rows().await, id);
    assert!(shell.hidden && shell.title.is_none());
    assert_eq!(shell.hidden_reason.as_deref(), Some("helper_offline"));
    h.advance(5 * SEC).await;
    assert_eq!(h.capturer.calls(), 0);

    // With no helper a browser window is denied at once (no wait).
    h.focus(firefox("Mail", 3, h.now())).await;
    let last = h.shell_rows().await.pop().unwrap();
    assert_eq!(last.hidden_reason.as_deref(), Some("helper_offline"));
    h.assert_privacy().await;
}

#[tokio::test]
async fn no_focus_closes_the_open_row_without_capture() {
    let h = recording().await;
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(500).await;
    h.focus(no_focus(T0 + 500)).await;
    let rows = h.shell_rows().await;
    assert_eq!(rows.len(), 1, "nothing opened");
    assert_eq!(rows[0].ended_at, Some(T0 + 500));
    h.advance(5 * SEC).await;
    assert_eq!(h.capturer.calls(), 0);
}

#[tokio::test]
async fn inputs_while_not_recording_are_not_written_and_the_last_focus_is_replayed() {
    let h = harness();
    h.focus(win("code", "main.rs", 1, T0)).await;
    assert!(
        h.session
            .on_browser(browser_ev(BrowserKind::Focus, "Docs", T0))
            .await
            .unwrap()
            .is_none()
    );
    let unpaired = BrowserEvent {
        token_ok: false,
        ..browser_ev(BrowserKind::Focus, "Docs", T0)
    };
    assert_eq!(
        h.session.on_browser(unpaired).await.unwrap(),
        Some(BrowserOutcome::PairingRequest {
            profile: "Work".into()
        }),
        "a pairing request is reported even while idle"
    );
    assert!(h.rows().await.is_empty());

    h.advance(MIN).await;
    h.session.start().await.unwrap();
    let rows = h.shell_rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].app_id.as_deref(), rows[0].started_at),
        (Some("code"), T0 + MIN),
        "replayed at the start instant"
    );
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);

    h.session.pause(None).await.unwrap();
    let paused_at = h.now();
    h.focus(win("term", "bash", 3, h.now())).await;
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 1, "nothing captured while paused");
    let rows = h.shell_rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].ended_at, Some(paused_at));

    h.session.resume().await.unwrap();
    let rows = h.shell_rows().await;
    assert_eq!(
        (rows[1].app_id.as_deref(), rows[1].started_at),
        (Some("term"), h.now())
    );
}

#[tokio::test]
async fn a_lock_closes_the_row_stops_capture_and_ignores_focus_until_unlocked() {
    let h = recording().await;
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.session
        .on_session_signal(SessionSignal::Locked, T0 + 500)
        .await
        .unwrap();
    h.advance(5 * SEC).await;
    assert_eq!(h.capturer.calls(), 0, "the settle capture was cancelled");
    h.focus(win("term", "bash", 3, h.now())).await;
    let shell = h.shell_rows().await;
    assert_eq!(shell[0].ended_at, Some(T0 + 500));
    assert!(
        shell.iter().all(|r| r.app_id.as_deref() != Some("term")),
        "no work row inside the gap"
    );
    h.session
        .on_session_signal(SessionSignal::Unlocked, h.now())
        .await
        .unwrap();
    h.focus(win("term", "bash", 3, h.now())).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
}

fn capture_notices(notices: &[FrameNotice]) -> usize {
    notices
        .iter()
        .filter(|n| {
            matches!(
                n,
                FrameNotice::Capture {
                    error: CaptureError::Capture(_),
                    ..
                }
            )
        })
        .count()
}

#[tokio::test]
async fn capturer_failures_reach_the_user_once_per_failure_streak() {
    let h = recording().await;
    h.capturer.fail.store(true, Ordering::SeqCst);
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    h.advance(MIN).await;
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 3);
    assert_eq!(capture_notices(&h.session.take_notices().await), 1);

    h.capturer.fail.store(false, Ordering::SeqCst);
    h.advance(MIN).await; // a kept frame ends the streak
    h.capturer.fail.store(true, Ordering::SeqCst);
    h.advance(MIN).await;
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 6);
    assert_eq!(
        capture_notices(&h.session.take_notices().await),
        1,
        "a new streak raises one new notice"
    );
}

#[tokio::test]
async fn hiding_an_app_hides_its_rows_discards_its_frames_and_hides_later_focus() {
    let h = recording().await;
    h.focus(win("code", "secret.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
    h.focus(win("term", "bash", 3, h.now())).await;

    assert_eq!(h.session.hide_app("code", &day()).await.unwrap(), 1);
    let rows = h.shell_rows().await;
    assert!(rows[0].hidden && rows[0].title.is_none() && rows[0].app_id.is_none());
    assert_eq!(rows[0].hidden_reason.as_deref(), Some("hidden_app"));
    assert!(!rows[1].hidden, "other apps are untouched");
    assert_eq!(
        h.text(&format!(
            "SELECT state FROM frames WHERE event_id = {}",
            rows[0].id
        ))
        .await
        .as_deref(),
        Some("purged"),
        "its frame never reaches the LLM"
    );

    h.focus(win("code", "secret.rs", 1, h.now())).await;
    h.advance(5 * SEC).await;
    let last = h.shell_rows().await.pop().unwrap();
    assert_eq!(last.hidden_reason.as_deref(), Some("hidden_app"));
    assert_eq!(h.capturer.calls(), 1, "a hidden app is never captured");
    h.assert_privacy().await;
}

#[tokio::test]
async fn hiding_the_focused_app_drops_a_capture_already_in_flight() {
    let h = recording().await;
    let hold = Arc::new(Semaphore::new(0));
    *h.capturer.hold.lock().unwrap() = Some(hold.clone());
    h.focus(win("code", "secret.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1, "the capture is running, unlocked");

    h.session.hide_app("code", &day()).await.unwrap();
    hold.add_permits(1);
    run_ready().await;
    assert_eq!(
        h.i64("SELECT count(*) FROM frames").await,
        0,
        "the frame finished after the hide is dropped"
    );
    h.assert_privacy().await;
}

#[tokio::test]
async fn the_frame_key_is_fetched_before_the_session_lock() {
    let h = harness();
    let hold = Arc::new(Semaphore::new(0));
    *h.keys.hold.lock().unwrap() = Some(hold.clone());
    let session = h.session.clone();
    let start = tokio::spawn(async move { session.start().await });
    run_ready().await;
    assert_eq!(h.keys.calls.load(Ordering::SeqCst), 1);
    // The keystore is still answering, yet the session is not locked (a
    // lock held across the key would make this time out).
    let status = tokio::time::timeout(std::time::Duration::from_millis(50), h.session.status())
        .await
        .expect("the session lock is free while the key is fetched");
    assert_eq!(status.phase, Phase::Idle);
    h.focus(win("code", "main.rs", 1, T0)).await;

    hold.add_permits(1);
    start.await.unwrap().unwrap();
    assert_eq!(h.phase().await, Phase::Recording);
    assert_eq!(
        h.shell_rows().await.len(),
        1,
        "the focus seen meanwhile is replayed"
    );
}

// Fix round 1, C1: a replayed focus is marked like a fresh one.

#[tokio::test]
async fn a_hidden_app_stays_hidden_when_resume_replays_its_focus() {
    let h = recording().await;
    h.focus(win("code", "secret.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
    h.session.hide_app("code", &day()).await.unwrap();

    h.session.pause(None).await.unwrap();
    h.advance(MIN).await;
    h.session.resume().await.unwrap();
    let resumed_at = h.now();
    let last = h.shell_rows().await.pop().unwrap();
    assert_eq!(last.started_at, resumed_at, "the replayed row");
    assert!(last.hidden && last.title.is_none() && last.app_id.is_none());
    assert_eq!(last.hidden_reason.as_deref(), Some("hidden_app"));
    h.advance(2 * MIN).await;
    assert_eq!(
        h.capturer.calls(),
        1,
        "a replayed hidden app is never captured"
    );
    h.assert_privacy().await;
}

#[tokio::test]
async fn a_hidden_app_stays_hidden_when_start_replays_its_focus() {
    let h = recording().await;
    h.focus(win("code", "secret.rs", 1, T0)).await;
    h.advance(1_500).await;
    h.session.hide_app("code", &day()).await.unwrap();
    h.session
        .stop_and_summarize(pass2(Arc::new(FakeLlmClient::new())))
        .await
        .unwrap();
    h.advance(MIN).await;

    h.session.start().await.unwrap();
    let last = h.shell_rows().await.pop().unwrap();
    assert_eq!(last.started_at, h.now());
    assert_eq!(last.hidden_reason.as_deref(), Some("hidden_app"));
    assert!(last.title.is_none());
    h.advance(2 * MIN).await;
    assert_eq!(h.capturer.calls(), 1);
    h.assert_privacy().await;
}

// Fix round 1, I1: a revocation still reaches a row that a gap or a pause
// already closed.

#[tokio::test]
async fn a_blur_after_a_lock_closed_the_row_still_revokes_it() {
    let h = recording().await;
    let id = allowed_firefox(&h).await;
    h.session
        .on_session_signal(SessionSignal::Locked, h.now() + 100)
        .await
        .unwrap();
    h.advance(300).await;
    h.session
        .on_browser(browser_ev(BrowserKind::Blur, "", h.now()))
        .await
        .unwrap();
    run_ready().await;
    let shell = row(&h.rows().await, id);
    assert!(shell.ended_at.is_some(), "the lock closed it");
    assert!(shell.hidden && shell.title.is_none());
    assert_eq!(shell.hidden_reason.as_deref(), Some("no_work_signal"));
    h.assert_privacy().await;
}

#[tokio::test]
async fn a_blur_while_paused_still_revokes_an_uncaptured_row() {
    let h = recording().await;
    let id = allowed_firefox(&h).await;
    h.session.pause(None).await.unwrap();
    h.advance(300).await;
    h.session
        .on_browser(browser_ev(BrowserKind::Blur, "", h.now()))
        .await
        .unwrap();
    run_ready().await;
    let shell = row(&h.rows().await, id);
    assert!(shell.hidden && shell.title.is_none());
    assert_eq!(
        h.rows().await.len(),
        2,
        "no new row is written while paused (the shell row and the browser row)"
    );
    h.assert_privacy().await;
}

// Fix round 1: a frame the store cannot take is a user notice, once per
// failure streak.

fn not_stored(notices: &[FrameNotice]) -> usize {
    notices
        .iter()
        .filter(|n| matches!(n, FrameNotice::FrameNotStored { .. }))
        .count()
}

#[tokio::test]
async fn a_frame_the_store_cannot_take_raises_one_notice_per_streak() {
    let h = recording().await;
    let fail = "CREATE TRIGGER no_frames BEFORE INSERT ON frames
                  BEGIN SELECT RAISE(ABORT, 'injected'); END;";
    h.session
        .with_store(|s| s.conn().execute_batch(fail).unwrap())
        .await;
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 2);
    assert_eq!(not_stored(&h.session.take_notices().await), 1);

    h.session
        .with_store(|s| s.conn().execute_batch("DROP TRIGGER no_frames;").unwrap())
        .await;
    h.advance(MIN).await; // stored: the streak ends
    assert_eq!(h.i64("SELECT count(*) FROM frames").await, 1);
    h.session
        .with_store(|s| s.conn().execute_batch(fail).unwrap())
        .await;
    h.advance(MIN).await;
    h.advance(MIN).await;
    assert_eq!(
        not_stored(&h.session.take_notices().await),
        1,
        "a new streak raises one new notice"
    );
}

#[tokio::test]
async fn full_database_raises_one_disk_full_notice() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("worklens.db")).unwrap();
    let h = harness_with(store, |_| {});
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    // A real SQLITE_FULL: the page budget is the current size plus one, and
    // each frame insert tries to grow the file by a megabyte.
    h.session
        .with_store(|s| {
            s.conn()
                .execute_batch("CREATE TABLE filler(b BLOB);")
                .unwrap();
            let pages: i64 = s
                .conn()
                .query_row("PRAGMA page_count", [], |r| r.get(0))
                .unwrap();
            s.conn()
                .query_row(
                    &format!("PRAGMA max_page_count = {}", pages + 1),
                    [],
                    |_| Ok(()),
                )
                .unwrap();
            s.conn()
                .execute_batch(
                    "CREATE TRIGGER grow BEFORE INSERT ON frames
                     BEGIN INSERT INTO filler VALUES (zeroblob(1000000)); END;",
                )
                .unwrap();
        })
        .await;
    h.advance(1_500).await;
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 2, "two failing frame stores");
    let notices = h.session.take_notices().await;
    let disk_full = notices
        .iter()
        .filter(|n| matches!(n, FrameNotice::DiskFull))
        .count();
    assert_eq!(disk_full, 1, "{notices:?}");
    assert_eq!(not_stored(&notices), 1, "the existing notice stays");
}

#[tokio::test]
async fn a_busy_streak_does_not_hide_a_later_disk_full() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("worklens.db")).unwrap();
    let h = harness_with(store, |_| {});
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.session
        .with_store(|s| {
            s.conn()
                .execute_batch(
                    "CREATE TRIGGER no_frames BEFORE INSERT ON frames
                     BEGIN SELECT RAISE(ABORT, 'injected'); END;",
                )
                .unwrap();
        })
        .await;
    h.advance(1_500).await;
    let notices = h.session.take_notices().await;
    assert_eq!(not_stored(&notices), 1);
    assert!(!notices.iter().any(|n| matches!(n, FrameNotice::DiskFull)));

    // Same failure streak (no frame stored since), now the disk fills up.
    h.session
        .with_store(|s| {
            s.conn()
                .execute_batch("DROP TRIGGER no_frames; CREATE TABLE filler(b BLOB);")
                .unwrap();
            let pages: i64 = s
                .conn()
                .query_row("PRAGMA page_count", [], |r| r.get(0))
                .unwrap();
            s.conn()
                .query_row(
                    &format!("PRAGMA max_page_count = {}", pages + 1),
                    [],
                    |_| Ok(()),
                )
                .unwrap();
            s.conn()
                .execute_batch(
                    "CREATE TRIGGER grow BEFORE INSERT ON frames
                     BEGIN INSERT INTO filler VALUES (zeroblob(1000000)); END;",
                )
                .unwrap();
        })
        .await;
    h.advance(MIN).await;
    let notices = h.session.take_notices().await;
    assert_eq!(
        not_stored(&notices),
        0,
        "the generic streak is not repeated"
    );
    let n = notices
        .iter()
        .filter(|n| matches!(n, FrameNotice::DiskFull))
        .count();
    assert_eq!(n, 1, "{notices:?}");
}

/// S4 final review I1, end to end: the work browser window is allowed, then
/// focus moves to a personal window after the settle tick checked the gate
/// but before the platform captured, and its FocusChanged is not routed
/// yet. The capture names the approved window; the platform reports the
/// window it captured; the personal frame never reaches the frame store.
#[tokio::test]
async fn a_capture_raced_by_a_focus_change_is_dropped_and_a_matching_one_kept() {
    let h = recording().await;
    let work = allowed_firefox(&h).await;
    h.capturer.focus_moves_to(Some(3)); // the personal window
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
    assert_eq!(
        h.capturer.targets()[0],
        CaptureTarget {
            window_id: Some(2),
            wm_class: Some("firefox".into()),
        }
    );
    assert_eq!(h.i64("SELECT count(*) FROM frames").await, 0);
    assert!(h.session.take_notices().await.is_empty());

    // Back on the approved window: the next periodic frame is kept.
    h.capturer.focus_moves_to(Some(2));
    h.advance(60_000).await;
    assert_eq!(h.capturer.calls(), 2);
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM frames WHERE event_id = {work}"
        ))
        .await,
        1
    );
    h.assert_privacy().await;
}

// ---- M1: browser rows end with the work time ----

/// The open Work browser row (allowed_firefox's, from T0 + 150 ms).
async fn open_browser_row(h: &Harness) -> Row {
    let rows: Vec<Row> = h
        .rows()
        .await
        .into_iter()
        .filter(|r| r.source == "browser")
        .collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows[0].clone()
}

#[tokio::test]
async fn a_pause_closes_the_open_browser_row_at_the_pause() {
    let h = recording().await;
    allowed_firefox(&h).await;
    assert_eq!(open_browser_row(&h).await.ended_at, None);
    h.advance(10 * MIN).await;
    let paused_at = h.now();
    h.session.pause(None).await.unwrap();
    assert_eq!(open_browser_row(&h).await.ended_at, Some(paused_at));
    // Thirty minutes of pause and a blur later, it still ends at the pause.
    h.advance(30 * MIN).await;
    h.session
        .on_browser(browser_ev(BrowserKind::Blur, "", h.now()))
        .await
        .unwrap();
    assert_eq!(open_browser_row(&h).await.ended_at, Some(paused_at));
}

#[tokio::test]
async fn an_away_gap_closes_the_open_browser_row_at_the_gap() {
    let h = recording().await;
    allowed_firefox(&h).await;
    h.advance(10 * MIN).await;
    let idle_at = h.now() - MIN;
    h.session
        .on_session_signal(SessionSignal::Idle, idle_at)
        .await
        .unwrap();
    assert_eq!(open_browser_row(&h).await.ended_at, Some(idle_at));
}

#[tokio::test]
async fn a_blur_while_not_recording_is_written_to_the_log() {
    let h = harness();
    // A browser row left open while idle (nothing else could open one).
    h.session
        .with_store(|s| {
            s.conn()
                .execute(
                    "INSERT INTO events(source, profile, browser, title, started_at)
                     VALUES ('browser', 'Work', 'firefox', 'Docs', ?1)",
                    [T0 - MIN],
                )
                .unwrap()
        })
        .await;
    let out = h
        .session
        .on_browser(browser_ev(BrowserKind::Blur, "", T0))
        .await
        .unwrap();
    assert_eq!(out, None, "nothing reported while not recording");
    assert_eq!(
        h.i64("SELECT ended_at FROM events WHERE source = 'browser'")
            .await,
        T0,
        "the blur ends the profile's row"
    );
}

// ---- M4: hiding reaches the whole local day ----

#[tokio::test]
async fn hiding_an_app_hides_its_rows_of_earlier_sessions_that_day() {
    let h = recording().await;
    // Yesterday's row of the app: outside the day, left alone.
    h.session
        .with_store(|s| {
            s.conn()
                .execute(
                    "INSERT INTO events(source, app_id, title, started_at, ended_at)
                     VALUES ('shell', 'code', 'yesterday.rs', ?1, ?2)",
                    [day().start_ms - 2 * 60 * MIN, day().start_ms - 60 * MIN],
                )
                .unwrap()
        })
        .await;
    h.focus(win("code", "morning.rs", 1, T0)).await;
    h.advance(10 * MIN).await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    h.session.stop_and_summarize(pass2(client)).await.unwrap();

    // Start replays the last focus (a second `code` row), then the user
    // moves on.
    h.session.start().await.unwrap();
    h.focus(win("term", "bash", 2, h.now())).await;
    assert_eq!(h.session.hide_app("code", &day()).await.unwrap(), 2);
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM events WHERE app_id = 'code' AND started_at >= {T0}"
        ))
        .await,
        0,
        "no row of the app is left visible today"
    );
    let rows = h.shell_rows().await;
    let morning = rows.iter().find(|r| r.started_at == T0).unwrap();
    assert!(morning.hidden && morning.title.is_none() && morning.app_id.is_none());
    assert_eq!(morning.hidden_reason.as_deref(), Some("hidden_app"));
    assert_eq!(
        h.text("SELECT title FROM events WHERE title = 'yesterday.rs'")
            .await
            .as_deref(),
        Some("yesterday.rs"),
        "another day's row is not touched"
    );
    h.assert_privacy().await;
}

#[tokio::test]
async fn hiding_while_idle_hides_the_days_rows() {
    let h = recording().await;
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(MIN).await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    h.session.stop_and_summarize(pass2(client)).await.unwrap();
    assert_eq!(h.phase().await, Phase::Idle);
    assert_eq!(h.session.hide_app("code", &day()).await.unwrap(), 1);
    assert!(h.shell_rows().await[0].hidden);
    h.assert_privacy().await;
}
