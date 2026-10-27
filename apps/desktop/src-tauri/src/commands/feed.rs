//! Feed commands: the day's activity rows, the header's evidence line and
//! the failed-batch notice.

use worklens_core::capture::frames::RetryScope;
use worklens_core::reports::evidence::{self, Evidence};
use worklens_core::reports::feed::{self, FEED_PAGE, FeedKind, FeedRow};

use crate::core::AppCore;
use crate::error::CommandError;
use crate::notices::map::sync_frames_waiting;
use crate::ui::{EvidenceView, FailedBatchView, FeedPageView, FeedRowView};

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

/// One page (200 rows) of today's feed, newest first; `before_ms` asks for
/// the page of rows older than that start time.
pub async fn get_feed(
    core: &AppCore,
    before_ms: Option<i64>,
) -> Result<FeedPageView, CommandError> {
    let day = core.zone.today(core.clock.now_ms());
    let page = core
        .session
        .with_store(|s| feed::feed(s, &day, before_ms, FEED_PAGE))
        .await?;
    Ok(FeedPageView {
        rows: page.rows.into_iter().map(row_view).collect(),
        has_earlier: page.has_earlier,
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

/// "Use fallback model": the next send tries the first fallback model, and
/// the failed and permanently failed batches are sent again. Returns the
/// batches sent.
pub async fn retry_with_fallback(core: &AppCore) -> Result<usize, CommandError> {
    core.sender.use_fallback_once();
    let sent = core
        .session
        .retry_spilled(RetryScope::FailedAndPermanent)
        .await?;
    sync_frames_waiting(core).await;
    Ok(sent)
}

#[cfg(test)]
mod tests {
    use worklens_core::capture::frames::FrameNotice;
    use worklens_core::events::ShellFocus;

    use super::*;
    use crate::commands::session::start_session;
    use crate::notices::map::map_frame_notice;
    use crate::testing::{MIN, T0, TestCore};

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
        let page = get_feed(&t.core, None).await.expect("feed");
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

    #[tokio::test]
    async fn failed_batches_and_retry_with_nothing_waiting() {
        let t = TestCore::build();
        assert!(
            get_failed_batches(&t.core)
                .await
                .expect("batches")
                .is_empty()
        );
        assert_eq!(retry_with_fallback(&t.core).await.expect("retry"), 0);
    }
}
