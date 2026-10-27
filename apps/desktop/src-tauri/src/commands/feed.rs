//! Feed commands: the day's activity rows, the header's evidence line and
//! the failed-batch notice.

use worklens_core::reports::evidence::{self, Evidence};
use worklens_core::reports::feed::{self, FEED_PAGE, FeedKind, FeedRow};
use worklens_core::telemetry::{AuditEvent, audit};

use crate::core::AppCore;
use crate::error::CommandError;
use crate::notices::map::sync_frames_waiting;
use crate::ui::{EvidenceView, FailedBatchView, FeedCursor, FeedPageView, FeedRowView};

fn kind_id(kind: FeedKind) -> &'static str {
    match kind {
        FeedKind::Captured => "captured",
        FeedKind::Visible => "visible",
        FeedKind::Hidden => "hidden",
        FeedKind::Away => "away",
        FeedKind::Manual => "manual",
    }
}

/// Hidden and away rows are rebuilt without an app or title here too, so a
/// row that somehow carried one still cannot reach the webview.
fn row_view(r: FeedRow) -> FeedRowView {
    let private = matches!(r.kind, FeedKind::Hidden | FeedKind::Away);
    FeedRowView {
        kind: kind_id(r.kind),
        event_id: r.event_id,
        started_at_ms: r.started_at_ms,
        ended_at_ms: r.ended_at_ms,
        app: r
            .app_id
            .as_deref()
            .filter(|_| !private)
            .map(feed::app_label),
        title: r.title.filter(|_| !private),
        reason: r.hidden_reason.map(|h| h.as_str()),
        count: r.count,
    }
}

/// One page (200 rows) of today's feed, newest first. `before_ms` and
/// `before_id` are the previous page's `cursor`.
pub async fn get_feed(
    core: &AppCore,
    before_ms: Option<i64>,
    before_id: Option<i64>,
) -> Result<FeedPageView, CommandError> {
    let day = core.zone.today(core.clock.now_ms());
    let before = before_ms.map(|ms| (ms, before_id.unwrap_or(i64::MAX)));
    let page = core
        .session
        .with_store(|s| feed::feed(s, &day, before, FEED_PAGE))
        .await?;
    let cursor = page
        .rows
        .last()
        .filter(|_| page.has_earlier)
        .map(|r| FeedCursor {
            before_ms: r.sort_ms,
            before_id: r.event_id,
        });
    Ok(FeedPageView {
        rows: page.rows.into_iter().map(row_view).collect(),
        has_earlier: page.has_earlier,
        cursor,
    })
}

/// The evidence line; `paused` (the first reason) whenever capture is paused.
pub async fn get_evidence(core: &AppCore) -> Result<EvidenceView, CommandError> {
    if let Some(reason) = core.refresh_status().await.capture_paused.first() {
        return Ok(EvidenceView::Paused { reason });
    }
    let now = core.clock.now_ms();
    let found = core
        .session
        .with_store(|s| evidence::evidence(s, now))
        .await?;
    Ok(match found {
        Evidence::Nothing => EvidenceView::Nothing,
        Evidence::Waiting => EvidenceView::Waiting,
        Evidence::Captured {
            at_ms,
            app_id,
            profile,
        } => EvidenceView::Captured {
            at_ms,
            app: app_id.as_deref().map(feed::app_label),
            profile,
        },
        Evidence::Hidden { reason } => EvidenceView::Hidden {
            reason: reason.as_str(),
        },
        Evidence::Away { since_ms } => EvidenceView::Away { since_ms },
    })
}

pub async fn get_failed_batches(core: &AppCore) -> Result<Vec<FailedBatchView>, CommandError> {
    let day = core.zone.today(core.clock.now_ms());
    let batches = core
        .session
        .with_store(|s| feed::failed_permanent_batches(s, &day))
        .await?;
    Ok(batches
        .into_iter()
        .map(|b| FailedBatchView {
            batch_id: b.batch_id,
            ordinal: b.ordinal,
            frames: b.frames,
        })
        .collect())
}

/// Retry on one "Batch N" notice: that batch's spilled frames are sent
/// again. Returns the batches sent (0 or 1).
pub async fn retry_batch(core: &AppCore, batch_id: i64) -> Result<usize, CommandError> {
    let sent = core.session.retry_batch(batch_id).await?;
    sync_frames_waiting(core).await;
    Ok(sent)
}

/// "Use fallback model" on one batch: the fallback is armed for that batch
/// id only, so a live batch or another batch's retry never takes it. The
/// send of that batch that reaches the model consumes it (a no-key or 401
/// send does not); it is disarmed again when nothing was dispatched (no
/// such batch, nothing spilled, an error), when the batch is discarded, and
/// when another batch is armed.
pub async fn retry_batch_with_fallback(
    core: &AppCore,
    batch_id: i64,
) -> Result<usize, CommandError> {
    core.sender.use_fallback_for(batch_id);
    let result = core.session.retry_batch(batch_id).await;
    if !matches!(result, Ok(n) if n > 0) {
        core.sender.clear_fallback_for(batch_id);
    }
    let sent = result?;
    sync_frames_waiting(core).await;
    Ok(sent)
}

/// Discard on one "Batch N" notice: only that batch's spilled frames go.
/// Returns the frames discarded.
pub async fn discard_batch(core: &AppCore, batch_id: i64) -> Result<usize, CommandError> {
    core.sender.clear_fallback_for(batch_id);
    let n = core.session.discard_batch(batch_id).await?;
    audit(&AuditEvent::DiscardFrames {
        batch_id: Some(batch_id),
        count: n,
    });
    sync_frames_waiting(core).await;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use worklens_core::capture::frames::FrameNotice;
    use worklens_core::events::ShellFocus;

    use super::*;
    use std::sync::Arc;

    use worklens_core::llm::error::LlmError;
    use worklens_core::store::Store;

    use crate::commands::session::{start_session, stop_and_summarize};
    use crate::notices::Condition;
    use crate::notices::map::map_frame_notice;
    use crate::testing::{
        FakePlatform, MIN, NeverLlm, Rig, T0, TestCore, eventually, record_one_frame_and_exit,
        settle,
    };

    fn focus(class: Option<&str>, title: &str, id: u64, hidden: bool, ts: i64) -> ShellFocus {
        ShellFocus {
            wm_class: class.map(str::to_owned),
            title: Some(title.to_owned()),
            window_id: Some(id),
            hidden,
            hidden_reason: None,
            ts_ms: ts,
        }
    }

    #[tokio::test]
    async fn paused_capture_overrides_evidence() {
        let t = TestCore::build();
        start_session(&t.core).await.expect("start");
        t.core
            .session
            .on_focus(focus(Some("org.gnome.Nautilus"), "Home", 1, false, T0))
            .await
            .expect("focus");
        assert_eq!(
            get_evidence(&t.core).await.expect("evidence"),
            EvidenceView::Waiting
        );
        map_frame_notice(&t.core, &FrameNotice::DiskFull).await;
        t.core.refresh_status().await;
        assert_eq!(
            get_evidence(&t.core).await.expect("evidence"),
            EvidenceView::Paused {
                reason: "disk_full"
            }
        );
    }

    #[tokio::test]
    async fn feed_dto_has_no_url_field() {
        let t = TestCore::build();
        start_session(&t.core).await.expect("start");
        let log = &t.core.session;
        log.on_focus(focus(Some("org.gnome.Nautilus"), "Home", 1, false, T0))
            .await
            .expect("focus");
        t.clock.set_ms(T0 + MIN);
        log.on_focus(focus(None, "Secret title", 2, true, T0 + MIN))
            .await
            .expect("hidden focus");
        let today = t.core.zone.today(T0);
        log.add_manual_task("Offline Project B", 30, &today, T0)
            .await
            .expect("manual");
        let page = get_feed(&t.core, None, None).await.expect("feed");
        assert_eq!(page.rows.len(), 3);
        let hidden = page
            .rows
            .iter()
            .find(|r| r.kind == "hidden")
            .expect("hidden row");
        assert_eq!(
            (hidden.app.as_deref(), hidden.title.as_deref()),
            (None, None)
        );
        assert_eq!(hidden.reason, Some("hidden_app"));
        let nautilus = page
            .rows
            .iter()
            .find(|r| r.kind == "visible")
            .expect("visible row");
        assert_eq!(nautilus.app.as_deref(), Some("Nautilus"));
        assert_eq!(nautilus.title.as_deref(), Some("Home"));
        let json = serde_json::to_value(&page).expect("serialises");
        let text = json.to_string();
        assert!(!text.to_lowercase().contains("url"), "{text}");
        assert!(!text.contains("Secret title"), "{text}");
        assert!(
            text.contains("hasEarlier") && text.contains("startedAtMs"),
            "{text}"
        );
        let evidence = serde_json::to_value(EvidenceView::Captured {
            at_ms: 1,
            app: None,
            profile: None,
        })
        .expect("serialises");
        assert_eq!(evidence["kind"], "captured");
        assert!(evidence.get("atMs").is_some(), "{evidence}");
    }

    #[test]
    fn row_view_drops_the_app_and_title_of_hidden_and_away_rows() {
        let row = |kind| FeedRow {
            kind,
            event_id: 1,
            started_at_ms: T0,
            ended_at_ms: Some(T0 + MIN),
            sort_ms: T0,
            app_id: Some("secret.app".into()),
            title: Some("Secret title".into()),
            hidden_reason: Some(worklens_core::events::HiddenReason::HiddenApp),
            count: 1,
        };
        for kind in [FeedKind::Hidden, FeedKind::Away] {
            let v = row_view(row(kind));
            assert_eq!((v.app, v.title), (None, None), "{kind:?}");
        }
        let v = row_view(row(FeedKind::Visible));
        assert_eq!(v.app.as_deref(), Some("App"));
        assert_eq!(v.title.as_deref(), Some("Secret title"));
    }

    /// A relaunch over a database whose last run left one spilled frame in a
    /// `failed_permanent` batch (two refusals at launch, plus `more` answers).
    async fn permanent_batch(more: usize) -> (TestCore, i64, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("worklens.db");
        let fake = Arc::new(FakePlatform::new());
        record_one_frame_and_exit(&path, &fake).await;
        let rig = Rig::over(Store::open(&path).expect("store"), fake);
        for _ in 0..2 + more {
            rig.llm.push_complete(Err(LlmError::Refusal));
        }
        let t = rig.launch().await;
        assert!(eventually(|| t.llm.requests().len() == 2).await);
        settle().await;
        let batches = get_failed_batches(&t.core).await.expect("batches");
        assert_eq!(batches.len(), 1);
        let id = batches[0].batch_id;
        (t, id, dir)
    }

    #[tokio::test]
    async fn failed_batches_are_listed_and_unknown_batches_do_nothing() {
        let t = TestCore::build();
        assert!(
            get_failed_batches(&t.core)
                .await
                .expect("batches")
                .is_empty()
        );
        assert_eq!(retry_batch(&t.core, 99).await.expect("retry"), 0);
        assert_eq!(discard_batch(&t.core, 99).await.expect("discard"), 0);
        let (t, id, _dir) = permanent_batch(0).await;
        assert_eq!(
            get_failed_batches(&t.core).await.expect("batches"),
            vec![FailedBatchView {
                batch_id: id,
                ordinal: 1,
                frames: 1
            }]
        );
    }

    #[tokio::test]
    async fn retry_batch_sends_that_batch_again() {
        let (t, id, _dir) = permanent_batch(2).await;
        assert_eq!(retry_batch(&t.core, id).await.expect("retry"), 1);
        assert!(
            eventually(|| t.llm.requests().len() == 4).await,
            "the batch was sent again"
        );
        assert_eq!(retry_batch(&t.core, id + 100).await.expect("none"), 0);
    }

    #[tokio::test]
    async fn discarding_a_batch_writes_one_audit_line() {
        use worklens_core::telemetry::testing::AuditCapture;
        let (t, id, _dir) = permanent_batch(0).await;
        let audit = AuditCapture::start();
        discard_batch(&t.core, id).await.expect("discard");
        assert_eq!(audit.kinds(), ["discard_frames"]);
        assert_eq!(audit.lines()[0].fields["batch_id"], format!("Some({id})"));
    }

    #[tokio::test]
    async fn discard_batch_purges_that_batch_and_clears_the_notice() {
        let (t, id, _dir) = permanent_batch(0).await;
        assert!(t.core.notices.is_active(Condition::FramesWaiting));
        assert_eq!(discard_batch(&t.core, id).await.expect("discard"), 1);
        assert!(!t.core.notices.is_active(Condition::FramesWaiting));
        assert!(
            get_failed_batches(&t.core)
                .await
                .expect("batches")
                .is_empty()
        );
        assert_eq!(discard_batch(&t.core, id).await.expect("again"), 0);
    }

    #[tokio::test]
    async fn discarding_a_batch_disarms_its_fallback() {
        let (t, id, _dir) = permanent_batch(0).await;
        t.core.sender.use_fallback_for(id);
        discard_batch(&t.core, id).await.expect("discard");
        assert!(!t.core.sender.fallback_armed());
        t.core.sender.use_fallback_for(id + 1);
        discard_batch(&t.core, id).await.expect("again");
        assert!(t.core.sender.fallback_armed(), "another batch's stays");
    }

    #[tokio::test]
    async fn fallback_is_armed_only_when_the_retry_dispatches() {
        // Nothing to send: not left armed.
        let t = TestCore::build();
        assert_eq!(
            retry_batch_with_fallback(&t.core, 99).await.expect("retry"),
            0
        );
        assert!(!t.core.sender.fallback_armed());

        // An error (a Stop is summarising): not left armed either.
        let t = TestCore::build();
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        start_session(&t.core).await.expect("start");
        let today = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &today, T0)
            .await
            .expect("manual");
        stop_and_summarize(&t.core).await.expect("stop");
        assert!(eventually(|| never.requests() == 1).await);
        let err = retry_batch_with_fallback(&t.core, 1)
            .await
            .expect_err("refused while summarising");
        assert_eq!(err.code, "invalid_transition");
        assert!(!t.core.sender.fallback_armed());

        // Dispatched: the send takes the flag (and the batch goes again).
        let (t, id, _dir) = permanent_batch(2).await;
        assert_eq!(
            retry_batch_with_fallback(&t.core, id).await.expect("retry"),
            1
        );
        assert!(eventually(|| t.llm.requests().len() == 4).await);
        assert!(!t.core.sender.fallback_armed(), "consumed by the send");
    }
}
