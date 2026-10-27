//! API Credits & Costs: the month's spend against the cap (the one place
//! that pauses and resumes capture for it), the chart bars and the session
//! table.

use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};
use worklens_core::capture::policy::PauseReason;
use worklens_core::reports::cost::{self, CostRowKind};
use worklens_core::store::StoreError;

use crate::core::AppCore;
use crate::error::CommandError;
use crate::notices::{Condition, NoticePayload};

/// The chart's span: this week (Monday first), this month, this year.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ChartRange {
    Week,
    Month,
    Year,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct BarView {
    pub label: String,
    pub usd: f64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CostRowView {
    /// "recording" | "summary"
    pub kind: &'static str,
    pub id: i64,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub calls: usize,
    pub usd: f64,
    pub unknown_cost_calls: usize,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CostsView {
    pub month_usd: f64,
    pub cap_usd: f64,
    pub month_tokens: i64,
    pub month_calls: usize,
    pub unknown_cost_calls: usize,
    pub bars: Vec<BarView>,
    pub rows: Vec<CostRowView>,
}

/// `[start, end)` in ms of the local days `first` up to (excluding) `next_first`.
fn span(core: &AppCore, first: NaiveDate, next_first: NaiveDate) -> (i64, i64) {
    (
        core.zone.day(first).start_ms,
        core.zone.day(next_first).start_ms,
    )
}

fn first_of_month(year: i32, month: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(NaiveDate::MIN)
}

/// First day of the month after `d`'s.
fn next_month(d: NaiveDate) -> NaiveDate {
    if d.month() == 12 {
        first_of_month(d.year() + 1, 1)
    } else {
        first_of_month(d.year(), d.month() + 1)
    }
}

/// The only place capture is paused and resumed for the spending cap: the
/// local month's spend at or over the cap pauses it (`spending_cap` pause
/// and notice); below the cap lifts both. Runs every minute from the poll,
/// after each summary and after the cap is saved. One check at a time
/// (`spend_cap_gate`): the cap is read under the gate, so the check that
/// follows a Raise cap always applies the new cap last.
pub async fn check_spend_cap(core: &AppCore) -> Result<(), CommandError> {
    let _gate = core.spend_cap_gate.lock().await;
    let today = core.zone.today(core.clock.now_ms()).day;
    let (from, to) = span(
        core,
        first_of_month(today.year(), today.month()),
        next_month(today),
    );
    let spent = core
        .session
        .with_store(|s| cost::total(s, from, to))
        .await?
        .usd;
    let over = spent >= core.settings.get().spend_cap_usd;
    let held = core
        .session
        .status()
        .await
        .capture_paused
        .contains(&PauseReason::SpendingCap);
    if over {
        if !held {
            tracing::info!(spent, "spending cap reached: capture paused");
            core.session.pause_capture(PauseReason::SpendingCap).await;
            core.refresh_status().await;
        }
        core.notices
            .set(Condition::SpendingCap, NoticePayload::None);
    } else {
        if held {
            tracing::info!(spent, "below the spending cap: capture resumed");
            core.session.resume_capture(PauseReason::SpendingCap).await;
            core.refresh_status().await;
        }
        core.notices.clear(Condition::SpendingCap);
    }
    Ok(())
}

fn weekday_label(i: u32) -> &'static str {
    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][i as usize % 7]
}

fn month_label(m: u32) -> &'static str {
    [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(m as usize + 11) % 12]
}

/// This month's figures, the chart bars for `range` and its table rows.
pub async fn get_costs(core: &AppCore, range: ChartRange) -> Result<CostsView, CommandError> {
    let today = core.zone.today(core.clock.now_ms()).day;
    let month_first = first_of_month(today.year(), today.month());
    let (m_from, m_to) = span(core, month_first, next_month(today));

    // (label, first day, day after) per bar.
    let mut slots: Vec<(String, NaiveDate, NaiveDate)> = Vec::new();
    match range {
        ChartRange::Week => {
            let monday = today - Duration::days(i64::from(today.weekday().num_days_from_monday()));
            for i in 0..7u32 {
                let d = monday + Duration::days(i64::from(i));
                slots.push((weekday_label(i).to_owned(), d, d + Duration::days(1)));
            }
        }
        ChartRange::Month => {
            let mut d = month_first;
            while d.month() == today.month() {
                let nxt = d + Duration::days(1);
                slots.push((d.day().to_string(), d, nxt));
                d = nxt;
            }
        }
        ChartRange::Year => {
            for m in 1..=12 {
                let first = first_of_month(today.year(), m);
                slots.push((month_label(m).to_owned(), first, next_month(first)));
            }
        }
    }
    let bounds: Vec<(i64, i64)> = slots.iter().map(|(_, a, b)| span(core, *a, *b)).collect();
    let from = bounds.first().map_or(m_from, |b| b.0);
    let to = bounds.last().map_or(m_to, |b| b.1);

    let (month, usage, totals, rows) = core
        .session
        .with_store(|s| -> Result<_, StoreError> {
            // Dollars as the cap counts them; requests and tokens as the
            // table lists them (no `key_info` checks).
            let month = cost::total(s, m_from, m_to)?;
            let usage = cost::report_total(s, m_from, m_to)?;
            let totals = bounds
                .iter()
                .map(|(a, b)| cost::total(s, *a, *b).map(|t| t.usd))
                .collect::<Result<Vec<_>, _>>()?;
            Ok((month, usage, totals, cost::cost_rows(s, from, to)?))
        })
        .await?;
    Ok(CostsView {
        month_usd: month.usd,
        cap_usd: core.settings.get().spend_cap_usd,
        month_tokens: usage.tokens,
        month_calls: usage.calls,
        unknown_cost_calls: month.unknown_cost_calls,
        bars: slots
            .into_iter()
            .zip(totals)
            .map(|((label, _, _), usd)| BarView { label, usd })
            .collect(),
        rows: rows
            .into_iter()
            .map(|r| CostRowView {
                kind: match r.kind {
                    CostRowKind::Session => "recording",
                    CostRowKind::Summary => "summary",
                },
                id: r.id,
                started_at_ms: r.started_at_ms,
                ended_at_ms: r.ended_at_ms,
                calls: r.calls,
                usd: r.usd,
                unknown_cost_calls: r.unknown_cost_calls,
            })
            .collect(),
    })
}

/// Validates and saves the monthly cap (a `validation` error with core's
/// inline copy otherwise), re-checks it at once, and returns the month view.
pub async fn set_spend_cap(core: &AppCore, usd: f64) -> Result<CostsView, CommandError> {
    core.save_settings(|s| s.spend_cap_usd = usd).await?;
    check_spend_cap(core).await?;
    get_costs(core, ChartRange::Month).await
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use worklens_core::capture::policy::PauseReason;
    use worklens_core::llm::summarise::{CallKind, LlmCallRecord, record_calls};
    use worklens_core::time::Clock;

    use super::*;
    use crate::notices::Condition;
    use crate::testing::TestCore;

    async fn spend(t: &TestCore, usd: f64, at: i64, draft: bool) {
        let call = LlmCallRecord {
            kind: if draft {
                CallKind::Pass2
            } else {
                CallKind::Pass1
            },
            batch_id: None,
            draft_id: None,
            model: "m".into(),
            prompt_tokens: 100,
            completion_tokens: 10,
            cost_usd: Some(usd),
            status: "ok",
            created_at: at,
        };
        t.core
            .session
            .with_store(|s| record_calls(s, &[call]))
            .await
            .expect("record call");
    }

    async fn held(t: &TestCore) -> Vec<PauseReason> {
        t.core.session.status().await.capture_paused
    }

    #[tokio::test]
    async fn reaching_the_cap_pauses_capture_and_sets_the_notice() {
        let t = TestCore::build();
        let now = t.clock.now_ms();
        spend(&t, 14.0, now - 1_000, false).await;
        check_spend_cap(&t.core).await.expect("check");
        assert!(!held(&t).await.contains(&PauseReason::SpendingCap));
        assert!(!t.core.notices.is_active(Condition::SpendingCap));

        spend(&t, 1.0, now - 500, true).await; // exactly the cap
        check_spend_cap(&t.core).await.expect("check");
        assert!(held(&t).await.contains(&PauseReason::SpendingCap));
        assert!(t.core.notices.is_active(Condition::SpendingCap));
        // Idempotent: the same state, no second notice.
        let before = t.sink.notices().len();
        check_spend_cap(&t.core).await.expect("check");
        assert_eq!(t.sink.notices().len(), before);
    }

    #[tokio::test]
    async fn raising_the_cap_clears_and_resumes() {
        let t = TestCore::build();
        let now = t.clock.now_ms();
        spend(&t, 20.0, now - 1_000, false).await;
        check_spend_cap(&t.core).await.expect("check");
        assert!(held(&t).await.contains(&PauseReason::SpendingCap));

        let err = set_spend_cap(&t.core, 0.0).await.expect_err("invalid");
        assert_eq!(err.code, "validation");
        assert!(held(&t).await.contains(&PauseReason::SpendingCap));

        let view = set_spend_cap(&t.core, 25.0).await.expect("raised");
        assert_eq!(view.cap_usd, 25.0);
        assert!((view.month_usd - 20.0).abs() < 1e-9);
        assert!(!held(&t).await.contains(&PauseReason::SpendingCap));
        assert!(!t.core.notices.is_active(Condition::SpendingCap));
        assert_eq!(t.core.settings.get().spend_cap_usd, 25.0);

        // Lowering it below the spend pauses again.
        set_spend_cap(&t.core, 10.0).await.expect("lowered");
        assert!(held(&t).await.contains(&PauseReason::SpendingCap));
        assert!(t.core.notices.is_active(Condition::SpendingCap));
    }

    #[tokio::test]
    async fn spend_cap_checks_run_one_at_a_time() {
        let t = TestCore::build();
        let now = t.clock.now_ms();
        spend(&t, 20.0, now - 1_000, false).await;
        // A check in progress (here: the gate held) holds back the next one.
        let gate = t.core.spend_cap_gate.lock().await;
        let core = t.core.clone();
        let mut next = tokio::spawn(async move { check_spend_cap(&core).await });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut next)
                .await
                .is_err(),
            "the second check waited"
        );
        assert!(!held(&t).await.contains(&PauseReason::SpendingCap));
        drop(gate);
        next.await.expect("join").expect("check");
        assert!(held(&t).await.contains(&PauseReason::SpendingCap));
    }

    #[tokio::test]
    async fn bars_cover_week_month_and_year() {
        // Thursday 15 April 2027: April has 30 days.
        let thu = Utc
            .with_ymd_and_hms(2027, 4, 15, 12, 0, 0)
            .single()
            .expect("time")
            .timestamp_millis();
        let t = TestCore::build();
        t.clock.set_ms(thu);
        let day = |m: u32, d: u32, h: u32| {
            Utc.with_ymd_and_hms(2027, m, d, h, 0, 0)
                .single()
                .expect("time")
                .timestamp_millis()
        };
        spend(&t, 1.0, day(4, 12, 9), false).await; // Monday of the week
        spend(&t, 2.0, day(4, 15, 9), true).await;
        spend(&t, 4.0, day(4, 1, 0), false).await; // month start, before the week
        spend(&t, 8.0, day(2, 3, 9), false).await; // February
        // A pass-2 call whose result was dropped: no draft, still counted.
        spend(&t, 0.5, day(4, 14, 9), true).await;

        for (range, n, total, first, last) in [
            (ChartRange::Week, 7, 3.5, "Mon", "Sun"),
            (ChartRange::Month, 30, 7.5, "1", "30"),
            (ChartRange::Year, 12, 15.5, "Jan", "Dec"),
        ] {
            let v = get_costs(&t.core, range).await.expect("costs");
            assert_eq!(v.bars.len(), n, "{range:?}");
            assert_eq!(v.bars[0].label, first);
            assert_eq!(v.bars[n - 1].label, last);
            let bars: f64 = v.bars.iter().map(|b| b.usd).sum();
            let rows: f64 = v.rows.iter().map(|r| r.usd).sum();
            assert!((bars - total).abs() < 1e-9, "{range:?} bars {bars}");
            assert!((rows - total).abs() < 1e-9, "{range:?} rows {rows}");
        }
        let week = get_costs(&t.core, ChartRange::Week).await.expect("costs");
        assert!((week.bars[0].usd - 1.0).abs() < 1e-9); // Monday
        assert!((week.bars[2].usd - 0.5).abs() < 1e-9); // Wednesday, the orphan
        assert!(week.rows.iter().any(|r| r.kind == "summary" && r.id < 0));
        let month = get_costs(&t.core, ChartRange::Month).await.expect("costs");
        assert!((month.month_usd - 7.5).abs() < 1e-9);
        assert_eq!(month.month_calls, 4);
    }

    #[tokio::test]
    async fn the_view_counts_leave_out_key_info_but_the_cap_keeps_it() {
        let t = TestCore::build();
        let now = t.clock.now_ms();
        spend(&t, 1.0, now - 2_000, false).await;
        let key_info = LlmCallRecord {
            kind: CallKind::KeyInfo,
            batch_id: None,
            draft_id: None,
            model: "m".into(),
            prompt_tokens: 7,
            completion_tokens: 3,
            cost_usd: Some(14.0),
            status: "ok",
            created_at: now - 1_000,
        };
        t.core
            .session
            .with_store(|s| record_calls(s, &[key_info]))
            .await
            .expect("record call");
        let v = get_costs(&t.core, ChartRange::Month).await.expect("costs");
        assert_eq!((v.month_calls, v.month_tokens), (1, 110));
        assert!((v.month_usd - 15.0).abs() < 1e-9, "the cap total");
        check_spend_cap(&t.core).await.expect("check");
        assert!(held(&t).await.contains(&PauseReason::SpendingCap));
    }
}
