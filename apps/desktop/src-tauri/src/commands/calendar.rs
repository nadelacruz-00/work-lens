//! Workload & Calendar: per-day work and away time for the anchor's week or
//! month, the week's capacity, the overwork notice and the project totals.
//!
//! Days are local (`core.zone`), weeks start on Monday. Minutes come from
//! `reports::calendar::day_summary`, the Report Studio Personal view's rules.

use std::collections::BTreeMap;

use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};
use worklens_core::reports::calendar::{self, DaySummary, OVERWORK_DAY_MINUTES};
use worklens_core::store::StoreError;
use worklens_core::time::DayRange;

use crate::core::AppCore;
use crate::error::CommandError;

/// The grid on screen.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GridMode {
    Week,
    Month,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AwayBlockView {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkBlockView {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMinutesView {
    /// `None` for Unassigned.
    pub project_id: Option<i64>,
    pub name: String,
    pub minutes: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DaySummaryView {
    /// `YYYY-MM-DD`, local.
    pub day: String,
    /// The day's local bounds (`core.zone`): midnight to the next midnight.
    pub start_ms: i64,
    pub end_ms: i64,
    pub work_minutes: i64,
    pub hidden_minutes: i64,
    /// Merged work stretches, clipped to the day (an open row to now).
    pub work: Vec<WorkBlockView>,
    pub away: Vec<AwayBlockView>,
    pub projects: Vec<ProjectMinutesView>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OverworkView {
    /// "week" | "day"
    pub kind: &'static str,
    pub minutes: i64,
    /// `YYYY-MM-DD` of the long day; `None` for a week.
    pub day: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CalendarView {
    pub mode: GridMode,
    /// Today, `YYYY-MM-DD` local.
    pub today: String,
    /// The anchor's week (7 days) or month, oldest first.
    pub days: Vec<DaySummaryView>,
    /// Tracked minutes in the anchor's Monday-first week.
    pub week_minutes: i64,
    pub capacity_hours: u32,
    pub overwork: Option<OverworkView>,
    /// Summed over the grid, most minutes first.
    pub projects: Vec<ProjectMinutesView>,
}

const FMT: &str = "%Y-%m-%d";

fn day_view(s: &DaySummary, bounds: &DayRange) -> DaySummaryView {
    DaySummaryView {
        day: s.day.format(FMT).to_string(),
        start_ms: bounds.start_ms,
        end_ms: bounds.end_ms,
        work_minutes: s.work_minutes,
        hidden_minutes: s.hidden_minutes,
        work: s
            .work
            .iter()
            .map(|w| WorkBlockView {
                start_ms: w.start_ms,
                end_ms: w.end_ms,
            })
            .collect(),
        away: s
            .away
            .iter()
            .map(|a| AwayBlockView {
                start_ms: a.start_ms,
                end_ms: a.end_ms,
            })
            .collect(),
        projects: s
            .projects
            .iter()
            .map(|p| ProjectMinutesView {
                project_id: p.project_id,
                name: p.name.clone(),
                minutes: p.minutes,
            })
            .collect(),
    }
}

fn week_of(anchor: NaiveDate) -> Vec<NaiveDate> {
    let monday = anchor - Duration::days(i64::from(anchor.weekday().num_days_from_monday()));
    (0..7).map(|i| monday + Duration::days(i)).collect()
}

fn month_of(anchor: NaiveDate) -> Vec<NaiveDate> {
    let first = anchor.with_day(1).unwrap_or(anchor);
    let mut out = Vec::new();
    let mut d = first;
    while d.month() == first.month() {
        out.push(d);
        match d.succ_opt() {
            Some(n) => d = n,
            None => break,
        }
    }
    out
}

/// The week-over-capacity notice first, else the longest day over the
/// overwork limit.
fn overwork(
    week_minutes: i64,
    capacity_hours: u32,
    days: &[DaySummaryView],
) -> Option<OverworkView> {
    if week_minutes > i64::from(capacity_hours) * 60 {
        return Some(OverworkView {
            kind: "week",
            minutes: week_minutes,
            day: None,
        });
    }
    days.iter()
        .filter(|d| d.work_minutes > OVERWORK_DAY_MINUTES)
        .max_by_key(|d| (d.work_minutes, std::cmp::Reverse(d.day.clone())))
        .map(|d| OverworkView {
            kind: "day",
            minutes: d.work_minutes,
            day: Some(d.day.clone()),
        })
}

/// The week or month around `anchor` (a local `YYYY-MM-DD`; anything else is
/// a `validation` error).
pub async fn get_calendar(
    core: &AppCore,
    mode: GridMode,
    anchor: String,
) -> Result<CalendarView, CommandError> {
    let anchor = NaiveDate::parse_from_str(anchor.trim(), FMT)
        .map_err(|_| CommandError::validation("Choose a valid date"))?;
    let now = core.clock.now_ms();
    let week = week_of(anchor);
    let grid = match mode {
        GridMode::Week => week.clone(),
        GridMode::Month => month_of(anchor),
    };
    let mut wanted = week.clone();
    wanted.extend(grid.iter().copied().filter(|d| !week.contains(d)));
    let zone = core.zone;
    let summaries = core
        .session
        .with_store(|s| -> Result<BTreeMap<NaiveDate, DaySummary>, StoreError> {
            wanted
                .iter()
                .map(|d| Ok((*d, calendar::day_summary(s, &zone.day(*d), now)?)))
                .collect()
        })
        .await?;
    let minutes_of = |d: &NaiveDate| summaries.get(d).map_or(0, |s| s.work_minutes);
    let week_minutes: i64 = week.iter().map(minutes_of).sum();
    let days: Vec<DaySummaryView> = grid
        .iter()
        .filter_map(|d| summaries.get(d))
        .map(|s| day_view(s, &zone.day(s.day)))
        .collect();

    let mut totals: Vec<ProjectMinutesView> = Vec::new();
    for p in days.iter().flat_map(|d| &d.projects) {
        match totals.iter_mut().find(|t| t.project_id == p.project_id) {
            Some(t) => t.minutes += p.minutes,
            None => totals.push(p.clone()),
        }
    }
    totals.sort_by(|a, b| b.minutes.cmp(&a.minutes).then_with(|| a.name.cmp(&b.name)));

    let capacity_hours = core.settings.get().weekly_capacity_hours;
    Ok(CalendarView {
        mode,
        today: core.zone.today(now).day.format(FMT).to_string(),
        overwork: overwork(week_minutes, capacity_hours, &days),
        days,
        week_minutes,
        capacity_hours,
        projects: totals,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestCore;
    use worklens_core::events::{EventLog, ShellFocus};

    const H: i64 = 3_600_000;
    /// 2027-01-11 (a Monday) 00:00 UTC.
    const MON: i64 = 1_799_625_600_000;

    async fn seed(t: &TestCore, rows: &[(i64, i64)]) {
        let rows = rows.to_vec();
        let clock = std::sync::Arc::new(t.clock.clone());
        t.core
            .session
            .with_store(move |s| {
                let mut log = EventLog::new(clock);
                for (start, end) in rows {
                    let focus = ShellFocus {
                        wm_class: Some("code".into()),
                        title: Some("Doc".into()),
                        window_id: Some(1),
                        hidden: false,
                        hidden_reason: None,
                        ts_ms: start,
                    };
                    log.on_shell_focus(s, &focus).expect("focus");
                    log.close_open(s, end).expect("close");
                }
            })
            .await;
    }

    #[tokio::test]
    async fn overwork_week_and_day_detection() {
        let t = TestCore::build();
        // Mon..Thu 9 h, Fri 5 h = 41 h against a 40 h capacity.
        let mut rows: Vec<(i64, i64)> = (0..4)
            .map(|d| (MON + d * 24 * H + 8 * H, MON + d * 24 * H + 17 * H))
            .collect();
        rows.push((MON + 4 * 24 * H + 8 * H, MON + 4 * 24 * H + 13 * H));
        seed(&t, &rows).await;
        assert_eq!(t.core.settings.get().weekly_capacity_hours, 40);

        let v = get_calendar(&t.core, GridMode::Week, "2027-01-13".into())
            .await
            .expect("week");
        assert_eq!(v.days.len(), 7);
        assert_eq!(v.days[0].day, "2027-01-11");
        assert_eq!((v.days[0].start_ms, v.days[0].end_ms), (MON, MON + 24 * H));
        assert_eq!(
            v.days[0].work,
            vec![WorkBlockView {
                start_ms: MON + 8 * H,
                end_ms: MON + 17 * H
            }]
        );
        assert_eq!((v.week_minutes, v.capacity_hours), (41 * 60, 40));
        assert_eq!(
            v.overwork,
            Some(OverworkView {
                kind: "week",
                minutes: 41 * 60,
                day: None
            })
        );
        assert_eq!(v.projects.len(), 1);
        assert_eq!(v.projects[0].minutes, 41 * 60);

        // Another week: one 11 h day, well under capacity.
        seed(&t, &[(MON + 7 * 24 * H + 7 * H, MON + 7 * 24 * H + 18 * H)]).await;
        let v = get_calendar(&t.core, GridMode::Week, "2027-01-18".into())
            .await
            .expect("long day");
        assert_eq!(v.week_minutes, 11 * 60);
        assert_eq!(
            v.overwork,
            Some(OverworkView {
                kind: "day",
                minutes: 11 * 60,
                day: Some("2027-01-18".into())
            })
        );

        // Exactly 10 h is not a long day; month mode lists every day.
        let quiet = get_calendar(&t.core, GridMode::Month, "2027-02-10".into())
            .await
            .expect("month");
        assert_eq!((quiet.days.len(), quiet.overwork), (28, None));
        let month = get_calendar(&t.core, GridMode::Month, "2027-01-20".into())
            .await
            .expect("month");
        assert_eq!(month.days.len(), 31);
        assert_eq!(month.week_minutes, 11 * 60);
        assert_eq!(month.projects[0].minutes, 52 * 60);

        let e = get_calendar(&t.core, GridMode::Week, "13/01/2027".into())
            .await
            .unwrap_err();
        assert_eq!(e.code, "validation");
    }
}
