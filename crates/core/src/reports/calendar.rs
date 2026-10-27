//! Workload & Calendar read model: one day's work, hidden and away time and
//! its per-project minutes. The minute rules are the Report Studio Personal
//! view's (`pass2::build_input`), so the two never disagree.

use chrono::NaiveDate;
use rusqlite::params;

use crate::eod::pass2;
use crate::store::{Store, StoreError};
use crate::time::{DayRange, Millis};

/// A day longer than this many tracked minutes raises the overwork notice.
pub const OVERWORK_DAY_MINUTES: i64 = 600;

/// An away (idle or locked) stretch, clipped to the day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwayBlock {
    pub start_ms: Millis,
    pub end_ms: Millis,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMinutes {
    /// `None` for Unassigned.
    pub project_id: Option<i64>,
    pub name: String,
    pub minutes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySummary {
    pub day: NaiveDate,
    pub work_minutes: i64,
    pub hidden_minutes: i64,
    pub away: Vec<AwayBlock>,
    pub projects: Vec<ProjectMinutes>,
}

/// The summary of `day`. Minutes come from `pass2::build_input` (work is the
/// union of each project's visible spans, so overlapping rows count once);
/// away blocks are the away rows clipped to the day, an open one ending at
/// `now_ms`.
pub fn day_summary(
    store: &Store,
    day: &DayRange,
    now_ms: Millis,
) -> Result<DaySummary, StoreError> {
    let input = pass2::build_input(store, day, Vec::new(), None)?;
    let projects = input
        .project_summaries
        .iter()
        .filter(|p| p.minutes > 0)
        .map(|p| ProjectMinutes {
            project_id: p.project_id,
            name: p.name.clone(),
            minutes: p.minutes,
        })
        .collect();
    Ok(DaySummary {
        day: day.day,
        work_minutes: input.work_minutes(),
        hidden_minutes: input.hidden_minutes,
        away: away_blocks(store, day, now_ms)?,
        projects,
    })
}

/// Away rows overlapping the day, oldest first, clipped to it. A row that
/// ended exactly at the day's start belongs to the day before.
fn away_blocks(
    store: &Store,
    day: &DayRange,
    now_ms: Millis,
) -> Result<Vec<AwayBlock>, StoreError> {
    let mut stmt = store.conn().prepare(
        "SELECT started_at, ended_at FROM events
         WHERE afk = 1 AND hidden = 0 AND source != 'browser'
           AND started_at < ?2 AND coalesce(ended_at, ?3) > ?1
         ORDER BY started_at, id",
    )?;
    let rows = stmt.query_map(params![day.start_ms, day.end_ms, now_ms], |r| {
        Ok((r.get::<_, Millis>(0)?, r.get::<_, Option<Millis>>(1)?))
    })?;
    let mut out = Vec::<AwayBlock>::new();
    for row in rows {
        let (start, end) = row?;
        let block = AwayBlock {
            start_ms: start.max(day.start_ms),
            end_ms: end.unwrap_or(now_ms).min(day.end_ms),
        };
        if block.end_ms <= block.start_ms {
            continue;
        }
        // Overlapping rows (a stale open row) show as one block.
        match out.last_mut() {
            Some(last) if block.start_ms <= last.end_ms => {
                last.end_ms = last.end_ms.max(block.end_ms);
            }
            _ => out.push(block),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{EventLog, ShellFocus, render_day};
    use crate::time::{Clock, FakeClock};
    use std::sync::Arc;

    const H: Millis = 3_600_000;
    const MIN: Millis = 60_000;
    /// A UTC midnight: 2027-01-15.
    const D: Millis = 1_800_000_000_000 - 1_800_000_000_000 % 86_400_000;

    fn range(offset_days: i64) -> DayRange {
        let start = D + offset_days * 24 * H;
        DayRange {
            day: chrono::DateTime::from_timestamp_millis(start)
                .unwrap()
                .date_naive(),
            start_ms: start,
            end_ms: start + 24 * H,
        }
    }

    fn raw(store: &Store, app: &str, start: Millis, end: Option<Millis>, afk: bool) {
        store
            .conn()
            .execute(
                "INSERT INTO events (source, app_id, title, started_at, ended_at, afk)
                 VALUES ('shell', ?1, 't', ?2, ?3, ?4)",
                params![app, start, end, afk],
            )
            .unwrap();
    }

    fn focus(class: &str, id: u64, ts: Millis) -> ShellFocus {
        ShellFocus {
            wm_class: Some(class.into()),
            title: Some("Doc".into()),
            window_id: Some(id),
            hidden: false,
            hidden_reason: None,
            ts_ms: ts,
        }
    }

    #[test]
    fn day_summary_matches_render_day() {
        let clock = FakeClock::new(D + 20 * H);
        let store = Store::open_in_memory().unwrap();
        raw(&store, "code", D + 9 * H, Some(D + 11 * H), false);
        raw(
            &store,
            "term",
            D + 11 * H,
            Some(D + 12 * H + 30 * MIN),
            false,
        );
        raw(
            &store,
            "idle",
            D + 12 * H + 30 * MIN,
            Some(D + 13 * H),
            true,
        );
        raw(
            &store,
            "code",
            D + 13 * H,
            Some(D + 15 * H + 15 * MIN),
            false,
        );
        store
            .conn()
            .execute(
                "INSERT INTO events (source, started_at, ended_at, hidden, hidden_reason)
                 VALUES ('shell', ?1, ?2, 1, 'hidden_app')",
                params![D + 15 * H + 15 * MIN, D + 16 * H],
            )
            .unwrap();
        let s = day_summary(&store, &range(0), clock.now_ms()).unwrap();
        let text = render_day(&store, Some(s.day), 0, &clock).unwrap();
        let mut sum = 0i64;
        for line in text.lines() {
            if line.contains("  Hidden  ") || line.contains("  Away  ") {
                continue;
            }
            let a: String = line.chars().take(5).collect();
            let b: String = line.chars().skip(6).take(5).collect();
            let m = |t: &String| {
                i64::from(t[..2].parse::<u32>().unwrap()) * 60
                    + i64::from(t[3..].parse::<u32>().unwrap())
            };
            sum += m(&b) - m(&a);
        }
        assert_eq!(sum, 345, "render_day total");
        assert_eq!(s.work_minutes, sum);
        assert_eq!(s.hidden_minutes, 45);
        assert_eq!(
            s.away,
            vec![AwayBlock {
                start_ms: D + 12 * H + 30 * MIN,
                end_ms: D + 13 * H
            }]
        );
        assert_eq!(s.projects.len(), 1);
        assert_eq!(s.projects[0].name, "Unassigned");
        assert_eq!(s.projects[0].minutes, sum);
    }

    #[test]
    fn a_row_across_midnight_splits_between_days() {
        let store = Store::open_in_memory().unwrap();
        raw(&store, "code", D + 22 * H, Some(D + 26 * H), false);
        // Ends exactly at the next midnight: belongs to the earlier day only.
        raw(&store, "vim", D + 23 * H, Some(D + 24 * H), false);
        let (a, b) = (
            day_summary(&store, &range(0), D + 30 * H).unwrap(),
            day_summary(&store, &range(1), D + 30 * H).unwrap(),
        );
        assert_eq!((a.work_minutes, b.work_minutes), (120, 120));
        assert_eq!(a.work_minutes + b.work_minutes, 240);
        let before = day_summary(&store, &range(-1), D + 30 * H).unwrap();
        assert_eq!(before.work_minutes, 0);
    }

    #[test]
    fn away_blocks_are_clipped_to_the_day() {
        let store = Store::open_in_memory().unwrap();
        raw(&store, "x", D - 2 * H, Some(D + H), true);
        raw(&store, "x", D + 23 * H, Some(D + 26 * H), true);
        // Open: ends at now.
        raw(&store, "x", D + 10 * H, None, true);
        // Ended exactly at the day's start: the earlier day's.
        raw(&store, "x", D - 3 * H, Some(D), true);
        let s = day_summary(&store, &range(0), D + 12 * H).unwrap();
        assert_eq!(
            s.away,
            vec![
                AwayBlock {
                    start_ms: D,
                    end_ms: D + H
                },
                AwayBlock {
                    start_ms: D + 10 * H,
                    end_ms: D + 12 * H
                },
                AwayBlock {
                    start_ms: D + 23 * H,
                    end_ms: D + 24 * H
                },
            ]
        );
        let next = day_summary(&store, &range(1), D + 30 * H).unwrap();
        // The open row (from 10:00, now = 06:00 the next day) and the 23:00-02:00
        // row overlap on the next day and show as one block.
        assert_eq!(
            next.away,
            vec![AwayBlock {
                start_ms: D + 24 * H,
                end_ms: D + 30 * H
            }]
        );
    }

    #[test]
    fn seeded_month_totals() {
        let clock = FakeClock::new(D);
        let store = Store::open_in_memory().unwrap();
        let mut log = EventLog::new(Arc::new(clock.clone()));
        // 20 working days (28 days minus weekends), 09:00-17:30 each.
        let mut worked = 0;
        for d in 0..28i64 {
            if d % 7 >= 5 {
                continue;
            }
            let base = D + d * 24 * H;
            log.on_shell_focus(&store, &focus("code", 1, base + 9 * H))
                .unwrap();
            log.close_open(&store, base + 17 * H + 30 * MIN).unwrap();
            worked += 1;
        }
        assert_eq!(worked, 20);
        let total: i64 = (0..28)
            .map(|d| {
                day_summary(&store, &range(d), D + 40 * 24 * H)
                    .unwrap()
                    .work_minutes
            })
            .sum();
        assert_eq!(total, 20 * 510);
        let weekend = day_summary(&store, &range(5), D + 40 * 24 * H).unwrap();
        assert_eq!(weekend.work_minutes, 0);
    }
}
