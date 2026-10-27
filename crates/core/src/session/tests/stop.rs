//! Stop & Summarize (F4, 4c, R8): drain, retry spills, pass 2, drafts.

use super::*;
use crate::eod::drafts::{finalize, insert_draft, latest_draft, reference_text};
use crate::eod::model::{EodDraft, EodItem};

fn draft(text: &str) -> EodDraft {
    EodDraft {
        done: Vec::new(),
        in_progress: vec![EodItem {
            text: text.into(),
            project_id: None,
        }],
        up_next: Vec::new(),
    }
}

/// Recording one captured minute of `code`: one frame in the open batch.
async fn recorded() -> Harness {
    let h = harness();
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
    h.advance(10 * SEC).await;
    h
}

#[tokio::test]
async fn a_zero_event_day_is_nothing_recorded_and_calls_no_llm() {
    let h = harness();
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    h.session.start().await.unwrap();
    // Away the whole time: rows exist, but no work.
    h.session
        .on_session_signal(SessionSignal::Locked, T0)
        .await
        .unwrap();
    h.advance(30 * MIN).await;

    let outcome = h.session.stop_and_summarize(pass2(client.clone())).await;
    assert!(
        matches!(outcome, Ok(SummaryOutcome::NothingRecorded)),
        "{outcome:?}"
    );
    assert!(client.requests().is_empty(), "pass 2 is not called");
    assert_eq!(
        h.i64("SELECT count(*) FROM eod_drafts").await,
        0,
        "no draft"
    );
    assert_eq!(h.i64("SELECT count(*) FROM llm_calls").await, 0);
    assert_eq!(h.phase().await, Phase::Idle);
}

#[tokio::test]
async fn a_recorded_day_inserts_a_draft_and_records_its_calls_with_the_draft_id() {
    let h = recorded().await;
    let earlier = day().day.pred_opt().unwrap();
    let yesterday = draft("Review the parser");
    let (prev_id, expected_ref) = h
        .session
        .with_store(|s| {
            let id = insert_draft(s, earlier, &yesterday, None, None, T0 - 86_400_000).unwrap();
            assert!(finalize(s, id, T0 - 80_000_000).unwrap());
            (id, reference_text(&yesterday))
        })
        .await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));

    let outcome = h
        .session
        .stop_and_summarize(pass2(client.clone()))
        .await
        .unwrap();
    let SummaryOutcome::Drafted(stored) = outcome else {
        panic!("expected a draft, got {outcome:?}");
    };
    assert_ne!(stored.id, prev_id);
    assert_eq!(stored.day, day().day);
    assert_eq!(stored.model.as_deref(), Some("m-pass2-used"));
    assert_eq!(stored.draft.done[0].text, "Shipped the session");
    assert_eq!(stored.yesterday_ref.as_deref(), Some(expected_ref.as_str()));
    let latest = h
        .session
        .with_store(|s| latest_draft(s, day().day).unwrap())
        .await;
    assert_eq!(latest.as_ref(), Some(&stored));

    let requests = client.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].user_text.contains(PASS1_TITLE), "pass-1 tasks");
    assert!(
        requests[0].user_text.contains("Review the parser"),
        "Yesterday's Ref (R8)"
    );
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM llm_calls WHERE kind = 'pass2' AND draft_id = {}",
            stored.id
        ))
        .await,
        1,
        "R8: calls recorded with the new draft's id"
    );
    assert_eq!(h.phase().await, Phase::Idle);
}

#[tokio::test]
async fn a_failed_pass_2_keeps_the_previous_draft() {
    let h = recorded().await;
    let previous = h
        .session
        .with_store(|s| {
            insert_draft(s, day().day, &draft("Earlier draft"), None, None, T0).unwrap()
        })
        .await;
    let events_before = h.rows().await.len();
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Err(LlmError::Rejected(400)));

    let outcome = h
        .session
        .stop_and_summarize(pass2(client.clone()))
        .await
        .unwrap();
    assert!(
        matches!(outcome, SummaryOutcome::Failed(LlmError::Rejected(400))),
        "{outcome:?}"
    );
    let latest = h
        .session
        .with_store(|s| latest_draft(s, day().day).unwrap())
        .await
        .unwrap();
    assert_eq!(latest.id, previous, "the draft stays the previous version");
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 1);
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE kind = 'pass2' AND draft_id IS NULL")
            .await,
        1,
        "the failed attempt is still recorded"
    );
    assert_eq!(h.rows().await.len(), events_before, "events untouched");
    assert_eq!(h.phase().await, Phase::Idle);
}

#[tokio::test]
async fn stop_waits_for_an_in_flight_batch_before_pass_2() {
    let h = recorded().await;
    let hold = Arc::new(Semaphore::new(0));
    *h.sender.hold.lock().unwrap() = Some(hold.clone());
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));

    let session = h.session.clone();
    let pass2_client = client.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(pass2(pass2_client)).await });
    run_ready().await;
    assert_eq!(h.sender.sent(), vec![1], "Stop sent the open batch");
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("sending")
    );
    assert_eq!(h.phase().await, Phase::Summarizing);
    assert!(client.requests().is_empty(), "pass 2 waits for the upload");
    assert!(!stop.is_finished());

    hold.add_permits(1);
    let outcome = stop.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Drafted(_)), "{outcome:?}");
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("done")
    );
    assert!(
        client.requests()[0].user_text.contains(PASS1_TITLE),
        "pass 2 saw the batch's result"
    );
}

#[tokio::test]
async fn stop_closes_open_shell_and_browser_rows_before_pass_2() {
    let h = harness();
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    h.focus(firefox("Docs", 2, T0)).await;
    h.advance(200).await;
    h.session
        .on_browser(browser_ev(BrowserKind::Focus, "Docs", T0 + 150))
        .await
        .unwrap();
    h.advance(10 * MIN).await;
    let stop_at = h.now();
    assert_eq!(
        h.i64("SELECT count(*) FROM events WHERE ended_at IS NULL")
            .await,
        2,
        "the shell and the browser row are open"
    );
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));

    let outcome = h
        .session
        .stop_and_summarize(pass2(client.clone()))
        .await
        .unwrap();
    assert!(matches!(outcome, SummaryOutcome::Drafted(_)), "{outcome:?}");
    assert_eq!(
        h.i64("SELECT count(*) FROM events WHERE ended_at IS NULL")
            .await,
        0
    );
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM events WHERE source IN ('shell', 'browser') AND ended_at = {stop_at}"
        ))
        .await,
        2,
        "both closed at the Stop instant"
    );
    assert!(
        client.requests()[0].user_text.contains("\"minutes\": 10"),
        "pass 2 counts the open row's time"
    );
}

#[tokio::test]
async fn stop_retries_spilled_batches_once_before_pass_2() {
    let h = harness_with(Store::open_in_memory().unwrap(), |d| {
        d.frames.batch_frames = 1;
    });
    h.sender.failures.lock().unwrap().push_back(true);
    h.session.start().await.unwrap();
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    assert_eq!(
        h.sender.sent(),
        vec![1],
        "one frame per batch: sent at once"
    );
    assert_eq!(
        h.text("SELECT state FROM frames").await.as_deref(),
        Some("spilled"),
        "the failed batch is spilled encrypted"
    );
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));

    let outcome = h
        .session
        .stop_and_summarize(pass2(client.clone()))
        .await
        .unwrap();
    assert!(matches!(outcome, SummaryOutcome::Drafted(_)), "{outcome:?}");
    assert_eq!(h.sender.sent(), vec![1, 1], "retried once, by Stop");
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("done")
    );
    assert_eq!(
        h.text("SELECT state FROM frames").await.as_deref(),
        Some("uploaded")
    );
    assert!(client.requests()[0].user_text.contains(PASS1_TITLE));
    assert!(
        h.keys.calls.load(Ordering::SeqCst) >= 2,
        "the key is fetched again for Stop's retry"
    );
}

#[tokio::test]
async fn an_upload_that_fails_during_the_stop_wait_is_retried_before_pass_2() {
    let h = recorded().await;
    let hold = Arc::new(Semaphore::new(0));
    *h.sender.hold.lock().unwrap() = Some(hold.clone());
    h.sender.failures.lock().unwrap().push_back(true);
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));

    let session = h.session.clone();
    let pass2_client = client.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(pass2(pass2_client)).await });
    run_ready().await;
    assert_eq!(h.sender.sent(), vec![1], "Stop sent the open batch");
    hold.add_permits(2); // the upload fails during the wait; its retry succeeds
    let outcome = stop.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Drafted(_)), "{outcome:?}");
    assert_eq!(h.sender.sent(), vec![1, 1], "retried once, after the wait");
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("done")
    );
    assert_eq!(
        h.text("SELECT state FROM frames").await.as_deref(),
        Some("uploaded")
    );
    assert!(client.requests()[0].user_text.contains(PASS1_TITLE));
}

#[tokio::test]
async fn an_upload_still_running_at_the_60_s_ceiling_is_spilled_and_not_retried() {
    let h = recorded().await;
    // Work of its own, so pass 2 runs even without the batch.
    h.session
        .add_manual_task("Planning", 30, &day(), T0)
        .await
        .unwrap();
    let hold = Arc::new(Semaphore::new(0));
    *h.sender.hold.lock().unwrap() = Some(hold.clone());
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));

    let session = h.session.clone();
    let pass2_client = client.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(pass2(pass2_client)).await });
    run_ready().await;
    h.advance(60 * SEC - 1).await;
    assert!(!stop.is_finished(), "not before the ceiling");
    assert!(client.requests().is_empty());
    h.advance(1).await;
    assert!(stop.is_finished(), "Stop ends at the 60 s ceiling");
    let outcome = stop.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Drafted(_)), "{outcome:?}");
    assert_eq!(h.sender.sent(), vec![1], "no time left to retry it");
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("failed")
    );
    assert_eq!(
        h.i64(
            "SELECT count(*) FROM frames WHERE state = 'spilled' AND bytes_encrypted IS NOT NULL"
        )
        .await,
        1
    );
    assert!(
        !client.requests()[0].user_text.contains(PASS1_TITLE),
        "pass 2 runs without the straggler's result"
    );
}

// ---- cancel safety (S4 final review I2, M5) ----

/// The Stop task is aborted while it waits for an upload: the session is
/// idle again, a new recording can start, and the batch is failed and
/// spilled encrypted, never left `sending`.
#[tokio::test]
async fn aborting_stop_mid_wait_leaves_the_session_idle_and_the_batch_spilled() {
    let h = recorded().await;
    let hold = Arc::new(Semaphore::new(0));
    *h.sender.hold.lock().unwrap() = Some(hold.clone());
    let client = Arc::new(FakeLlmClient::new());

    let session = h.session.clone();
    let pass2_client = client.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(pass2(pass2_client)).await });
    run_ready().await;
    assert_eq!(h.phase().await, Phase::Summarizing);
    assert_eq!(h.sender.sent(), vec![1], "Stop sent the open batch");

    stop.abort();
    assert!(stop.await.unwrap_err().is_cancelled());
    run_ready().await;
    assert_eq!(h.phase().await, Phase::Idle);
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("failed")
    );
    assert_eq!(
        h.i64(
            "SELECT count(*) FROM frames WHERE state = 'spilled' AND bytes_encrypted IS NOT NULL"
        )
        .await,
        1
    );
    assert!(client.requests().is_empty(), "no pass 2");
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 0);
    let id = h.session.status().await.session_id.unwrap();
    assert_eq!(h.session_row(id).await.0, "idle");
    h.session.start().await.unwrap();
    assert_eq!(h.phase().await, Phase::Recording);
}

#[tokio::test]
async fn cancelling_stop_mid_wait_spills_skips_pass_2_and_returns_cancelled() {
    let h = recorded().await;
    let hold = Arc::new(Semaphore::new(0));
    *h.sender.hold.lock().unwrap() = Some(hold.clone());
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let deps = pass2(client.clone());
    let cancel = deps.cancel.clone();

    let session = h.session.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(deps).await });
    run_ready().await;
    assert_eq!(h.phase().await, Phase::Summarizing);
    cancel.cancel();
    let outcome = stop.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Cancelled), "{outcome:?}");
    assert_eq!(h.phase().await, Phase::Idle);
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("failed")
    );
    assert_eq!(
        h.text("SELECT last_error FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("stop cancelled before the upload finished")
    );
    assert_eq!(
        h.i64(
            "SELECT count(*) FROM frames WHERE state = 'spilled' AND bytes_encrypted IS NOT NULL"
        )
        .await,
        1
    );
    assert_eq!(h.sender.sent(), vec![1], "no retry after a cancel");
    assert!(client.requests().is_empty(), "pass 2 skipped");
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 0);
    // The held upload, released now, changes nothing.
    hold.add_permits(1);
    run_ready().await;
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("failed")
    );
}

#[tokio::test]
async fn cancelling_stop_during_pass_2_keeps_the_previous_draft() {
    let h = recorded().await;
    let previous = h
        .session
        .with_store(|s| {
            insert_draft(s, day().day, &draft("Earlier draft"), None, None, T0).unwrap()
        })
        .await;
    // The first pass-2 attempt times out; the retry waits on the fake timer.
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Err(LlmError::Timeout));
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let deps = pass2(client.clone());
    let cancel = deps.cancel.clone();

    let session = h.session.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(deps).await });
    run_ready().await;
    assert_eq!(client.requests().len(), 1, "pass 2 is running");
    assert!(!stop.is_finished());
    cancel.cancel();
    let outcome = stop.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Cancelled), "{outcome:?}");
    assert_eq!(h.phase().await, Phase::Idle);
    let latest = h
        .session
        .with_store(|s| latest_draft(s, day().day).unwrap())
        .await
        .unwrap();
    assert_eq!(latest.id, previous, "draft untouched");
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 1);
    h.advance(10 * MIN).await;
    assert_eq!(client.requests().len(), 1, "no retry after the cancel");
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE kind = 'pass2' AND draft_id IS NULL")
            .await,
        1,
        "the attempt that reached the model is recorded (spend)"
    );
}

/// M5: shutdown while summarizing cancels Stop and waits for it, so the
/// old Stop can never act on a later recording.
#[tokio::test]
async fn shutdown_while_summarizing_cancels_stop_and_waits_for_it() {
    let h = recorded().await;
    let hold = Arc::new(Semaphore::new(0));
    *h.sender.hold.lock().unwrap() = Some(hold.clone());
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));

    let session = h.session.clone();
    let pass2_client = client.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(pass2(pass2_client)).await });
    run_ready().await;
    assert_eq!(h.phase().await, Phase::Summarizing);

    h.session.shutdown().await.unwrap();
    run_ready().await;
    assert!(stop.is_finished(), "shutdown waited for Stop");
    let outcome = stop.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Cancelled), "{outcome:?}");
    assert_eq!(h.phase().await, Phase::Idle);
    assert!(client.requests().is_empty());
    assert_eq!(
        h.text("SELECT state FROM batches WHERE id = 1")
            .await
            .as_deref(),
        Some("failed")
    );

    // A later recording is not touched by the old Stop.
    h.sender.hold.lock().unwrap().take();
    h.session.start().await.unwrap();
    h.focus(win("code", "lib.rs", 4, h.now())).await;
    h.advance(1_500).await;
    assert_eq!(
        h.i64("SELECT count(*) FROM frames WHERE state = 'captured'")
            .await,
        1,
        "the new recording's frame is held for its batch, not spilled"
    );
}

// ---- Studio: Yesterday's Ref override, Merge Day, midnight (S6b) ----

#[tokio::test]
async fn stop_uses_override_and_session_filter() {
    let h = harness();
    let earlier = day().day.pred_opt().unwrap();
    h.session
        .with_store(|s| {
            // A finalized ref the override replaces.
            let id = insert_draft(
                s,
                earlier,
                &draft("Finalized item"),
                None,
                None,
                T0 - 86_400_000,
            )
            .unwrap();
            assert!(finalize(s, id, T0 - 80_000_000).unwrap());
            // An earlier recording of the same day, left out by Merge Day.
            s.conn()
                .execute_batch(&format!(
                    "INSERT INTO sessions(id, started_at, ended_at, state)
                       VALUES (1, {a}, {b}, 'idle');
                     INSERT INTO events(session_id, source, app_id, title, started_at, ended_at)
                       VALUES (1, 'shell', 'code', 'Unmerged morning work', {a}, {b});
                     INSERT INTO events(session_id, source, title, started_at, ended_at)
                       VALUES (NULL, 'manual', 'Planning by hand', {a}, {c});",
                    a = T0 - 180 * MIN,
                    b = T0 - 120 * MIN,
                    c = T0 - 150 * MIN,
                ))
                .unwrap();
        })
        .await;
    h.session.start().await.unwrap();
    let current = h.session.status().await.session_id.unwrap();
    assert_ne!(current, 1);
    h.focus(win("code", "Merged afternoon work", 1, T0)).await;
    h.advance(10 * MIN).await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let reference = "Done: hand-edited ref; In progress: Override item; Up next: nothing";
    let deps = Pass2Deps {
        yesterday_override: Some(reference.into()),
        sessions: Some(vec![current]),
        ..pass2(client.clone())
    };

    let outcome = h.session.stop_and_summarize(deps).await.unwrap();
    let SummaryOutcome::Drafted(stored) = outcome else {
        panic!("expected a draft, got {outcome:?}");
    };
    assert_eq!(stored.yesterday_ref.as_deref(), Some(reference));
    let requests = client.requests();
    assert_eq!(requests.len(), 1);
    let input = sent_input(&requests[0]);
    assert_eq!(input.yesterday_ref.as_deref(), Some(reference));
    assert!(!requests[0].user_text.contains("Finalized item"));
    let titles: Vec<&str> = input
        .project_summaries
        .iter()
        .flat_map(|p| p.top_titles.iter().map(String::as_str))
        .collect();
    assert_eq!(titles, vec!["Merged afternoon work"]);
    assert_eq!(
        input
            .manual_tasks
            .iter()
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>(),
        vec!["Planning by hand"],
        "an unsessioned manual task always counts"
    );
    assert!(!requests[0].user_text.contains("Unmerged morning work"));
    assert_eq!(input.work_minutes(), 10 + 30);
}

/// Review Focus 2: a recording from 23:30 stopped at 00:05 summarises the
/// new day only, and the window that ended at midnight is not attributed
/// to it.
#[tokio::test]
async fn stop_after_midnight_summarises_the_new_day_only() {
    let h = harness();
    let day2 = DayRange::in_zone(day().day.succ_opt().unwrap(), &Utc);
    h.timer.clock().set_ms(day2.start_ms - 30 * MIN);
    h.session.start().await.unwrap();
    h.focus(win("code", "Late night fix", 1, h.now())).await;
    h.advance(30 * MIN).await;
    assert_eq!(h.now(), day2.start_ms);
    h.focus(win("code", "Morning plan", 2, day2.start_ms)).await;
    h.advance(5 * MIN).await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let deps = Pass2Deps {
        day: day2,
        ..pass2(client.clone())
    };

    let outcome = h.session.stop_and_summarize(deps).await.unwrap();
    let SummaryOutcome::Drafted(stored) = outcome else {
        panic!("expected a draft, got {outcome:?}");
    };
    assert_eq!(stored.day, day2.day);
    let input = sent_input(&client.requests()[0]);
    assert_eq!(input.day, day2.day);
    assert_eq!(input.work_minutes(), 5, "only 00:00-00:05");
    let titles: Vec<&str> = input
        .project_summaries
        .iter()
        .flat_map(|p| p.top_titles.iter().map(String::as_str))
        .collect();
    assert_eq!(titles, vec!["Morning plan"]);
    assert!(
        input.tasks.iter().all(|t| t.minutes <= 5),
        "pass-1 tasks are clipped to the new day: {:?}",
        input.tasks
    );
}
