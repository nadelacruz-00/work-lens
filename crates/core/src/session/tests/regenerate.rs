//! Regenerate (Report Studio): pass 2 again on an idle day, a new draft row.

use super::*;
use crate::eod::drafts::{insert_draft, latest_draft};
use crate::eod::model::{EodDraft, EodItem};

fn draft(text: &str) -> EodDraft {
    EodDraft {
        done: vec![EodItem {
            text: text.into(),
            project_id: None,
        }],
        ..Default::default()
    }
}

/// Idle, with a manual task and an earlier draft of the day; returns the
/// earlier draft's id.
async fn idle_day_with_a_draft(h: &Harness) -> i64 {
    h.session
        .add_manual_task("Planning", 30, &day(), T0)
        .await
        .unwrap();
    h.session
        .with_store(|s| {
            insert_draft(s, day().day, &draft("First version"), None, None, T0).unwrap()
        })
        .await
}

#[tokio::test]
async fn regenerate_is_refused_unless_idle() {
    let h = harness();
    let client = Arc::new(FakeLlmClient::new());
    h.session.start().await.unwrap();
    let refused = h.session.regenerate(pass2(client.clone())).await;
    assert!(
        matches!(
            refused,
            Err(SessionError::InvalidTransition {
                from: Phase::Recording,
                command: Command::Regenerate
            })
        ),
        "{refused:?}"
    );
    assert_eq!(Command::Regenerate.as_str(), "regenerate");

    h.session.pause(None).await.unwrap();
    let refused = h.session.regenerate(pass2(client.clone())).await;
    assert!(
        matches!(
            refused,
            Err(SessionError::InvalidTransition {
                from: Phase::Paused,
                command: Command::Regenerate
            })
        ),
        "{refused:?}"
    );
    h.session.resume().await.unwrap();

    // Summarizing: a Stop waits for an upload.
    h.focus(win("code", "main.rs", 1, T0)).await;
    h.advance(1_500).await;
    h.advance(10 * SEC).await;
    let hold = Arc::new(Semaphore::new(0));
    *h.sender.hold.lock().unwrap() = Some(hold.clone());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let session = h.session.clone();
    let stop_client = client.clone();
    let stop = tokio::spawn(async move { session.stop_and_summarize(pass2(stop_client)).await });
    run_ready().await;
    assert_eq!(h.phase().await, Phase::Summarizing);
    let refused = h.session.regenerate(pass2(client.clone())).await;
    assert!(
        matches!(
            refused,
            Err(SessionError::InvalidTransition {
                from: Phase::Summarizing,
                command: Command::Regenerate
            })
        ),
        "{refused:?}"
    );
    assert!(client.requests().is_empty(), "no pass 2 from the refusal");
    hold.add_permits(1);
    let outcome = stop.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Drafted(_)), "{outcome:?}");
    assert_eq!(
        h.i64("SELECT count(*) FROM eod_drafts").await,
        1,
        "Stop's only"
    );

    // Idle again: allowed.
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let outcome = h.session.regenerate(pass2(client.clone())).await.unwrap();
    assert!(matches!(outcome, SummaryOutcome::Drafted(_)), "{outcome:?}");
    assert_eq!(h.phase().await, Phase::Idle);
}

#[tokio::test]
async fn regenerate_writes_a_new_row_with_the_override_ref() {
    let h = harness();
    let first = idle_day_with_a_draft(&h).await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let reference = "Done: edited ref; In progress: Override item; Up next: nothing";
    let deps = Pass2Deps {
        yesterday_override: Some(reference.into()),
        ..pass2(client.clone())
    };

    let outcome = h.session.regenerate(deps).await.unwrap();
    let SummaryOutcome::Drafted(stored) = outcome else {
        panic!("expected a draft, got {outcome:?}");
    };
    assert_ne!(stored.id, first);
    assert_eq!(stored.day, day().day);
    assert_eq!(stored.yesterday_ref.as_deref(), Some(reference));
    assert_eq!(stored.model.as_deref(), Some("m-pass2-used"));
    assert_eq!(stored.finalized_at_ms, None);
    let requests = client.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].user_text.contains("Override item"));
    assert!(requests[0].user_text.contains("Planning"));
    assert_eq!(
        sent_input(&requests[0]).yesterday_ref.as_deref(),
        Some(reference)
    );
    let latest = h
        .session
        .with_store(|s| latest_draft(s, day().day).unwrap())
        .await;
    assert_eq!(latest.as_ref(), Some(&stored), "the new row is the latest");
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM eod_drafts WHERE id = {first}"
        ))
        .await,
        1,
        "the old row stays"
    );
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 2);
    assert_eq!(h.phase().await, Phase::Idle);
}

#[tokio::test]
async fn regenerate_records_pass2_calls_with_the_draft_id() {
    let h = harness();
    idle_day_with_a_draft(&h).await;
    // A rate limit, then the draft: two attempts, both recorded.
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Err(LlmError::RateLimited));
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let session = h.session.clone();
    let regen_client = client.clone();
    let regen = tokio::spawn(async move { session.regenerate(pass2(regen_client)).await });
    run_ready().await;
    h.advance(10 * MIN).await;
    let outcome = regen.await.unwrap().unwrap();
    let SummaryOutcome::Drafted(stored) = outcome else {
        panic!("expected a draft, got {outcome:?}");
    };
    assert_eq!(client.requests().len(), 2);
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM llm_calls WHERE kind = 'pass2' AND draft_id = {}",
            stored.id
        ))
        .await,
        2
    );
    assert_eq!(h.i64("SELECT count(*) FROM llm_calls").await, 2);

    // A failure keeps every row and records the attempt without a draft.
    client.push_complete(Err(LlmError::Rejected(400)));
    let outcome = h.session.regenerate(pass2(client.clone())).await.unwrap();
    assert!(
        matches!(outcome, SummaryOutcome::Failed(LlmError::Rejected(400))),
        "{outcome:?}"
    );
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 2);
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE draft_id IS NULL")
            .await,
        1
    );
}

#[tokio::test]
async fn regenerate_on_an_empty_day_writes_nothing() {
    let h = harness();
    let client = Arc::new(FakeLlmClient::new());
    let outcome = h.session.regenerate(pass2(client.clone())).await.unwrap();
    assert!(
        matches!(outcome, SummaryOutcome::NothingRecorded),
        "{outcome:?}"
    );
    assert!(client.requests().is_empty());
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 0);
    assert_eq!(h.i64("SELECT count(*) FROM llm_calls").await, 0);
}

#[tokio::test]
async fn cancelled_regenerate_writes_nothing() {
    let h = harness();
    let first = idle_day_with_a_draft(&h).await;
    // The first attempt times out; the retry waits on the fake timer.
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Err(LlmError::Timeout));
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let deps = pass2(client.clone());
    let cancel = deps.cancel.clone();
    let session = h.session.clone();
    let regen = tokio::spawn(async move { session.regenerate(deps).await });
    run_ready().await;
    assert_eq!(client.requests().len(), 1, "pass 2 is running");
    assert!(!regen.is_finished());
    cancel.cancel();
    let outcome = regen.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Cancelled), "{outcome:?}");
    h.advance(10 * MIN).await;
    assert_eq!(client.requests().len(), 1, "no retry after the cancel");
    let latest = h
        .session
        .with_store(|s| latest_draft(s, day().day).unwrap())
        .await
        .unwrap();
    assert_eq!(latest.id, first);
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 1);
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE kind = 'pass2' AND draft_id IS NULL")
            .await,
        1,
        "the attempt that reached the model is still recorded (spend)"
    );
    assert_eq!(h.i64("SELECT count(*) FROM llm_calls").await, 1);
    assert_eq!(h.phase().await, Phase::Idle);

    // A token already cancelled: nothing is sent at all.
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let deps = pass2(client.clone());
    deps.cancel.cancel();
    let outcome = h.session.regenerate(deps).await.unwrap();
    assert!(matches!(outcome, SummaryOutcome::Cancelled), "{outcome:?}");
    assert!(client.requests().is_empty());
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 1);
}

/// A cancel that arrives after pass 2 returned, while the result waits for
/// the session lock: no draft row, but every call is recorded.
#[tokio::test]
async fn a_cancel_after_pass_2_returned_drops_the_draft_but_records_the_calls() {
    let h = harness();
    let first = idle_day_with_a_draft(&h).await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Err(LlmError::RateLimited));
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let deps = pass2(client.clone());
    let cancel = deps.cancel.clone();
    let session = h.session.clone();
    let regen = tokio::spawn(async move { session.regenerate(deps).await });
    run_ready().await;
    assert_eq!(client.requests().len(), 1, "in the rate-limit backoff");

    // Hold the session lock so the result waits for it, then let pass 2
    // finish and cancel before the write.
    let guard = h.session.shared.lock().await;
    h.timer.advance_ms(10 * MIN);
    run_ready().await;
    assert_eq!(client.requests().len(), 2, "pass 2 returned its draft");
    assert!(!regen.is_finished(), "waiting for the lock to write");
    cancel.cancel();
    drop(guard);

    let outcome = regen.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Cancelled), "{outcome:?}");
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 1);
    let latest = h
        .session
        .with_store(|s| latest_draft(s, day().day).unwrap())
        .await
        .unwrap();
    assert_eq!(latest.id, first);
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE kind = 'pass2' AND draft_id IS NULL")
            .await,
        2,
        "both attempts recorded, with no draft"
    );
}

/// Start, record and Stop all finish while Regenerate waits in its retry
/// backoff: its result is stale and dropped (Cancelled), Stop's draft stays
/// the latest, and its calls are still recorded.
#[tokio::test]
async fn a_regenerate_overtaken_by_a_recording_writes_no_row() {
    let h = harness();
    let first = idle_day_with_a_draft(&h).await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Err(LlmError::RateLimited));
    client.push_complete(Ok(completion(
        r#"{"done":[{"text":"Stale regenerate","projectId":null}]}"#,
    )));
    let session = h.session.clone();
    let regen_client = client.clone();
    let regen = tokio::spawn(async move { session.regenerate(pass2(regen_client)).await });
    run_ready().await;
    assert_eq!(client.requests().len(), 1, "in the rate-limit backoff");

    // A whole recording, no fake time passing.
    h.session.start().await.unwrap();
    h.session
        .add_manual_task("Recorded meanwhile", 15, &day(), T0)
        .await
        .unwrap();
    let stop_client = Arc::new(FakeLlmClient::new());
    stop_client.push_complete(Ok(completion(DRAFT_JSON)));
    let outcome = h
        .session
        .stop_and_summarize(pass2(stop_client.clone()))
        .await
        .unwrap();
    let SummaryOutcome::Drafted(stopped) = outcome else {
        panic!("expected Stop's draft, got {outcome:?}");
    };
    assert!(!regen.is_finished());

    h.advance(10 * MIN).await;
    let outcome = regen.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Cancelled), "{outcome:?}");
    assert_eq!(client.requests().len(), 2, "its pass 2 did finish");
    let latest = h
        .session
        .with_store(|s| latest_draft(s, day().day).unwrap())
        .await
        .unwrap();
    assert_eq!(latest.id, stopped.id, "Stop's draft is the latest");
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 2);
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM eod_drafts WHERE id NOT IN ({first}, {})",
            stopped.id
        ))
        .await,
        0,
        "no row from the stale regenerate"
    );
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE kind = 'pass2' AND draft_id IS NULL")
            .await,
        2,
        "the stale regenerate's calls are recorded without a draft"
    );
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM llm_calls WHERE draft_id = {}",
            stopped.id
        ))
        .await,
        1
    );
}

/// A recording started (and still running) while Regenerate was in pass 2:
/// its result is dropped too.
#[tokio::test]
async fn a_regenerate_finishing_during_a_recording_writes_no_row() {
    let h = harness();
    idle_day_with_a_draft(&h).await;
    let client = Arc::new(FakeLlmClient::new());
    client.push_complete(Err(LlmError::RateLimited));
    client.push_complete(Ok(completion(DRAFT_JSON)));
    let session = h.session.clone();
    let regen_client = client.clone();
    let regen = tokio::spawn(async move { session.regenerate(pass2(regen_client)).await });
    run_ready().await;
    h.session.start().await.unwrap();
    h.advance(10 * SEC).await;
    let outcome = regen.await.unwrap().unwrap();
    assert!(matches!(outcome, SummaryOutcome::Cancelled), "{outcome:?}");
    assert_eq!(h.i64("SELECT count(*) FROM eod_drafts").await, 1);
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE draft_id IS NULL")
            .await,
        2
    );
    assert_eq!(h.phase().await, Phase::Recording);
}
