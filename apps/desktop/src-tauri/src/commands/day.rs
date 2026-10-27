//! Day commands: the offline task form and the Live Workspace's day summary.

use std::collections::HashSet;

use serde::Serialize;
use worklens_core::eod::drafts;

use crate::core::AppCore;
use crate::error::CommandError;

/// Whether today has a draft, and the last finalized report before today.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DayOverview {
    /// `YYYY-MM-DD`, local.
    pub today: String,
    pub has_draft: bool,
    pub yesterday: Option<YesterdayLine>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct YesterdayLine {
    pub finalized_at_ms: i64,
    pub projects: usize,
}

/// A task of `minutes` placed today, starting now. A bad title or length is a
/// `validation` error carrying core's inline copy.
pub async fn add_manual_task(
    core: &AppCore,
    title: String,
    minutes: u32,
) -> Result<i64, CommandError> {
    let now = core.clock.now_ms();
    let day = core.zone.today(now);
    Ok(core
        .session
        .add_manual_task(&title, minutes, &day, now)
        .await?)
}

pub async fn get_day_overview(core: &AppCore) -> Result<DayOverview, CommandError> {
    let today = core.zone.today(core.clock.now_ms());
    let day = today.day;
    let (has_draft, yesterday) = core
        .session
        .with_store(|s| -> Result<_, worklens_core::store::StoreError> {
            let has_draft = drafts::latest_draft(s, day)?.is_some();
            let yesterday = drafts::yesterday_ref(s, day)?.map(|d| {
                let items = d
                    .draft
                    .done
                    .iter()
                    .chain(&d.draft.in_progress)
                    .chain(&d.draft.up_next);
                let projects = items
                    .filter_map(|i| i.project_id)
                    .collect::<HashSet<_>>()
                    .len();
                YesterdayLine {
                    finalized_at_ms: d.finalized_at_ms.unwrap_or(d.created_at_ms),
                    projects,
                }
            });
            Ok((has_draft, yesterday))
        })
        .await?;
    Ok(DayOverview {
        today: day.format("%Y-%m-%d").to_string(),
        has_draft,
        yesterday,
    })
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use worklens_core::eod::model::{EodDraft, EodItem};

    use super::*;
    use crate::testing::{T0, TestCore};

    fn item(p: Option<i64>) -> EodItem {
        EodItem {
            text: "x".into(),
            project_id: p,
        }
    }

    #[tokio::test]
    async fn add_manual_task_uses_today_and_maps_validation() {
        let t = TestCore::build();
        let id = add_manual_task(&t.core, "  Standup ".into(), 15)
            .await
            .expect("added");
        assert!(id > 0);
        assert!(t.timeline().await.contains("Standup"));

        let e = add_manual_task(&t.core, "   ".into(), 15)
            .await
            .unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            ("validation", "Give the task a name")
        );
        for m in [0, 1441] {
            let e = add_manual_task(&t.core, "x".into(), m).await.unwrap_err();
            assert_eq!(
                (e.code, e.message.as_str()),
                ("validation", "1 to 1,440 minutes")
            );
        }
    }

    #[tokio::test]
    async fn day_overview_counts_yesterdays_projects() {
        let t = TestCore::build();
        let today = t.core.zone.today(T0).day;
        let none = get_day_overview(&t.core).await.expect("overview");
        assert_eq!(none.today, today.format("%Y-%m-%d").to_string());
        assert!(!none.has_draft && none.yesterday.is_none());

        let yday = today.pred_opt().expect("yesterday");
        let old = NaiveDate::from_ymd_opt(2000, 1, 1).expect("date");
        let draft = EodDraft {
            done: vec![item(Some(1)), item(Some(1)), item(None)],
            in_progress: vec![item(Some(2))],
            up_next: vec![],
        };
        let (final_at, older_at) = (T0 - 5_000, T0 - 9_000);
        t.core
            .session
            .with_store(|s| {
                let a = drafts::insert_draft(s, yday, &draft, None, None, final_at).expect("a");
                drafts::finalize(s, a, final_at).expect("final a");
                let b = drafts::insert_draft(s, old, &draft, None, None, older_at).expect("b");
                drafts::finalize(s, b, older_at).expect("final b");
                // today's own draft is not "yesterday"
                drafts::insert_draft(s, today, &EodDraft::default(), None, None, T0).expect("c");
            })
            .await;
        let got = get_day_overview(&t.core).await.expect("overview");
        assert!(got.has_draft);
        assert_eq!(
            got.yesterday,
            Some(YesterdayLine {
                finalized_at_ms: final_at,
                projects: 2
            })
        );
    }
}
