//! Launch recovery: orphaned open rows (shell, AFK gap, browser), crashed
//! sessions rows and frames lost from memory.

use super::*;

/// When the crashed run started (two hours before the relaunch at T0).
const C0: Millis = T0 - 2 * 60 * MIN;

fn crashed_store(sql: &str) -> Store {
    let store = Store::open_in_memory().unwrap();
    store
        .conn()
        .execute_batch(&format!(
            "INSERT INTO sessions(id, started_at, state) VALUES (1, {C0}, 'recording');
             {sql}"
        ))
        .unwrap();
    store
}

#[tokio::test]
async fn launch_closes_orphaned_rows_at_the_last_known_activity() {
    let last = C0 + 40 * MIN;
    let store = crashed_store(&format!(
        "INSERT INTO events(id, source, app_id, title, started_at, ended_at)
           VALUES (1, 'shell', 'code', 'main.rs', {C0}, {C0} + {MIN} * 10),
                  (2, 'shell', 'term', 'bash', {C0} + {MIN} * 10, NULL);
         INSERT INTO events(id, source, profile, title, started_at)
           VALUES (3, 'browser', 'Work', 'Docs', {C0} + {MIN} * 5);
         -- a manual task placed later today is not evidence of activity
         INSERT INTO events(id, source, title, started_at, ended_at)
           VALUES (4, 'manual', 'Planning', {T0} + {MIN} * 120, {T0} + {MIN} * 180);
         INSERT INTO batches(id, session_id, state, opened_at) VALUES (1, 1, 'open', {last});
         INSERT INTO frames(event_id, batch_id, captured_at, dhash, state)
           VALUES (2, 1, {last}, 0, 'captured');"
    ));
    let h = harness_with(store, |_| {});

    let rec = *h.session.recovery();
    assert_eq!(rec.closed_rows, 2, "the shell and the browser row");
    assert_eq!(rec.closed_at_ms, Some(last));
    assert_eq!(rec.ended_sessions, 1);
    assert_eq!(
        rec.lost_frames.map(|l| (l.from_ms, l.frames)),
        Some((last, 1)),
        "frames held only in memory are reported once"
    );
    let rows = h.rows().await;
    assert_eq!(
        rows[1].ended_at,
        Some(last),
        "the open shell row ends at the last activity, not at its start or now"
    );
    assert_eq!(rows[2].ended_at, Some(last), "the browser row too");
    assert_eq!(
        rows[0].ended_at,
        Some(C0 + 10 * MIN),
        "closed rows untouched"
    );
    assert_eq!(
        h.i64("SELECT count(*) FROM events WHERE ended_at IS NULL")
            .await,
        0
    );
    assert_eq!(h.session_row(1).await, ("idle".into(), None, Some(last)));
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("failed")
    );
    assert_eq!(h.phase().await, Phase::Idle);
}

#[tokio::test]
async fn an_orphaned_afk_gap_is_closed_so_focus_is_recorded_again() {
    let gap = C0 + 5 * MIN;
    let store = crashed_store(&format!(
        "INSERT INTO events(id, source, app_id, title, started_at, ended_at)
           VALUES (1, 'shell', 'code', 'main.rs', {C0}, {gap});
         INSERT INTO events(id, source, started_at, afk, afk_reason)
           VALUES (2, 'shell', {gap}, 1, 'locked');"
    ));
    let h = harness_with(store, |_| {});
    let rec = *h.session.recovery();
    assert_eq!((rec.closed_rows, rec.closed_at_ms), (1, Some(gap)));
    assert_eq!(rec.lost_frames, None);
    assert_eq!(
        h.rows().await[1].ended_at,
        Some(gap),
        "nothing after its start is known: the gap ends at its start"
    );

    h.session.start().await.unwrap();
    h.focus(win("term", "bash", 3, T0)).await;
    let last = h.shell_rows().await.pop().unwrap();
    assert_eq!(
        (last.app_id.as_deref(), last.started_at, last.afk),
        (Some("term"), T0, false),
        "the focus is not Ignored"
    );
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
    assert_eq!(h.session.status().await.away, None);
}

#[tokio::test]
async fn a_clean_database_needs_no_recovery() {
    let h = harness();
    assert_eq!(*h.session.recovery(), LaunchRecovery::default());
}

#[tokio::test]
async fn with_no_activity_before_now_orphans_close_at_their_own_start() {
    // The clock went backwards: everything the last run wrote is "later".
    let later = T0 + 60 * MIN;
    let store = Store::open_in_memory().unwrap();
    store
        .conn()
        .execute_batch(&format!(
            "INSERT INTO sessions(id, started_at, state) VALUES (1, {later}, 'recording');
             INSERT INTO events(id, source, app_id, title, started_at)
               VALUES (1, 'shell', 'code', 'main.rs', {later});
             INSERT INTO events(id, source, started_at, afk, afk_reason)
               VALUES (2, 'shell', {later} + {MIN}, 1, 'idle');"
        ))
        .unwrap();
    let h = harness_with(store, |_| {});
    let rec = *h.session.recovery();
    assert_eq!((rec.closed_rows, rec.ended_sessions), (2, 1));
    let rows = h.rows().await;
    assert_eq!(rows[0].ended_at, Some(later));
    assert_eq!(rows[1].ended_at, Some(later + MIN), "no gap is left open");
    assert_eq!(h.session_row(1).await.0, "idle");

    h.session.start().await.unwrap();
    h.focus(win("term", "bash", 3, T0)).await;
    assert_eq!(
        h.shell_rows().await.pop().unwrap().app_id.as_deref(),
        Some("term"),
        "focus is recorded, not Ignored"
    );
}
