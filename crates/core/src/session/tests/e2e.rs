//! End to end: focus → gate → capture → batch (real pass 1 over a fake
//! client) → Stop & Summarize → draft, with the privacy invariant checked.

use super::*;
use crate::capture::frames::SummariseSender;
use crate::llm::RecordingSleeper;

const PASS1_JSON: &str = r#"{"overview":"Coded","tasks":[{"title":"Write the session module","category":"Development","fromFrame":0,"toFrame":2,"confidence":0.9}]}"#;

#[tokio::test]
async fn focus_to_draft_end_to_end_keeps_personal_windows_out() {
    let pass1 = Arc::new(FakeLlmClient::new());
    pass1.push_complete(Ok(completion(PASS1_JSON)));
    let p1 = pass1.clone();
    let h = harness_with(Store::open_in_memory().unwrap(), move |d| {
        d.sender = Arc::new(SummariseSender {
            client: p1,
            clock: d.clock.clone(),
            sleeper: Arc::new(RecordingSleeper::new()),
            policy: RetryPolicy::default(),
            model: "m-pass1".into(),
            fallback_models: Vec::new(),
            never_include: Vec::new(),
        });
    });
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();

    // Work in the editor: the settle frame and one periodic frame.
    h.focus(win("code", "session.rs", 1, T0)).await;
    h.advance(1_500).await;
    h.advance(MIN).await;
    assert_eq!(h.capturer.calls(), 2);

    // A personal browser window: no work-profile event, so denied.
    h.focus(firefox("My bank", 2, h.now())).await;
    h.advance(5 * SEC).await;
    assert_eq!(h.capturer.calls(), 2, "never captured");

    // A work tab: the profile's focus event allows it.
    let ts = h.now();
    h.focus(firefox("Design doc", 3, ts)).await;
    h.advance(100).await;
    h.session
        .on_browser(browser_ev(BrowserKind::Focus, "Design doc", ts + 50))
        .await
        .unwrap();
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 3);
    h.advance(20 * SEC).await;

    let pass2_client = Arc::new(FakeLlmClient::new());
    pass2_client.push_complete(Ok(completion(DRAFT_JSON)));
    let outcome = h
        .session
        .stop_and_summarize(pass2(pass2_client.clone()))
        .await
        .unwrap();
    let SummaryOutcome::Drafted(stored) = outcome else {
        panic!("expected a draft, got {outcome:?}");
    };
    assert_eq!(stored.draft.done[0].text, "Shipped the session");

    // Pass 1 saw the three kept frames, annotated, and nothing personal.
    let p1 = pass1.requests();
    assert_eq!(p1.len(), 1, "Stop sent the open batch");
    assert_eq!(p1[0].images.len(), 3);
    assert!(p1[0].user_text.contains("session.rs"));
    assert!(p1[0].user_text.contains("Design doc"));
    assert!(
        !p1[0].user_text.contains("My bank"),
        "a denied window never reaches the LLM"
    );
    // Pass 2 summarised pass 1's task.
    let p2 = pass2_client.requests();
    assert_eq!(p2.len(), 1);
    assert!(p2[0].user_text.contains("Write the session module"));
    assert!(!p2[0].user_text.contains("My bank"));

    // Store state after Stop.
    h.assert_privacy().await;
    let bank = h
        .shell_rows()
        .await
        .into_iter()
        .find(|r| r.started_at == T0 + 1_500 + MIN)
        .unwrap();
    assert!(bank.hidden && bank.title.is_none());
    assert_eq!(
        h.i64(
            "SELECT count(*) FROM frames f JOIN events e ON e.id = f.event_id WHERE e.hidden = 1"
        )
        .await,
        0,
        "no frame of a hidden row"
    );
    assert_eq!(
        h.i64("SELECT count(*) FROM frames WHERE state = 'uploaded' AND bytes_encrypted IS NULL")
            .await,
        3
    );
    assert_eq!(
        h.i64("SELECT count(*) FROM events WHERE ended_at IS NULL")
            .await,
        0
    );
    assert_eq!(
        h.i64("SELECT count(*) FROM llm_calls WHERE kind = 'pass1' AND batch_id = 1")
            .await,
        1
    );
    assert_eq!(
        h.i64(&format!(
            "SELECT count(*) FROM llm_calls WHERE kind = 'pass2' AND draft_id = {}",
            stored.id
        ))
        .await,
        1
    );
    assert_eq!(h.session_row(1).await.0, "idle");
}
