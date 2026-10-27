//! The recording sessions of a day (Merge Day picks which feed pass 2).

use crate::store::{Store, StoreError};
use crate::time::{DayRange, Millis};

/// One `sessions` row as Merge Day lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSpan {
    pub id: i64,
    pub started_at_ms: Millis,
    /// `None` while it is still recording.
    pub ended_at_ms: Option<Millis>,
}

/// The sessions overlapping `day`, oldest first. A session that ended
/// exactly at the day's start belongs to the day before (the same rule as
/// pass 2's input); one still recording overlaps every day from its start.
pub fn day_sessions(store: &Store, day: &DayRange) -> Result<Vec<SessionSpan>, StoreError> {
    let mut stmt = store.conn().prepare(
        "SELECT id, started_at, ended_at FROM sessions
         WHERE started_at < ?2
           AND (ended_at IS NULL OR ended_at > ?1 OR started_at >= ?1)
         ORDER BY started_at, id",
    )?;
    let rows = stmt
        .query_map([day.start_ms, day.end_ms], |r| {
            Ok(SessionSpan {
                id: r.get(0)?,
                started_at_ms: r.get(1)?,
                ended_at_ms: r.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    const MIN: Millis = 60_000;
    const START: Millis = 1_800_000_000_000;

    fn day() -> DayRange {
        DayRange {
            day: NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
            start_ms: START,
            end_ms: START + 1440 * MIN,
        }
    }

    fn session(s: &Store, id: i64, start: Millis, end: Option<Millis>) {
        s.conn()
            .execute(
                "INSERT INTO sessions(id, started_at, ended_at, state) VALUES (?1, ?2, ?3, 'idle')",
                rusqlite::params![id, start, end],
            )
            .unwrap();
    }

    #[test]
    fn day_sessions_overlap_the_day() {
        let s = Store::open_in_memory().unwrap();
        assert!(day_sessions(&s, &day()).unwrap().is_empty());
        let d = day();
        session(&s, 1, d.start_ms - 120 * MIN, Some(d.start_ms - 60 * MIN)); // the day before
        session(&s, 2, d.start_ms - 30 * MIN, Some(d.start_ms)); // ends at midnight
        session(&s, 3, d.start_ms - 10 * MIN, Some(d.start_ms + 5 * MIN)); // across midnight
        session(&s, 7, d.start_ms + 60 * MIN, Some(d.start_ms + 90 * MIN));
        session(&s, 5, d.start_ms + 30 * MIN, Some(d.start_ms + 40 * MIN));
        session(&s, 6, d.end_ms - 5 * MIN, None); // still recording
        session(&s, 8, d.end_ms, Some(d.end_ms + MIN)); // the next day
        session(&s, 9, d.start_ms + 100 * MIN, Some(d.start_ms + 100 * MIN)); // zero-length
        let got = day_sessions(&s, &d).unwrap();
        assert_eq!(
            got,
            vec![
                SessionSpan {
                    id: 3,
                    started_at_ms: d.start_ms - 10 * MIN,
                    ended_at_ms: Some(d.start_ms + 5 * MIN)
                },
                SessionSpan {
                    id: 5,
                    started_at_ms: d.start_ms + 30 * MIN,
                    ended_at_ms: Some(d.start_ms + 40 * MIN)
                },
                SessionSpan {
                    id: 7,
                    started_at_ms: d.start_ms + 60 * MIN,
                    ended_at_ms: Some(d.start_ms + 90 * MIN)
                },
                SessionSpan {
                    id: 9,
                    started_at_ms: d.start_ms + 100 * MIN,
                    ended_at_ms: Some(d.start_ms + 100 * MIN)
                },
                SessionSpan {
                    id: 6,
                    started_at_ms: d.end_ms - 5 * MIN,
                    ended_at_ms: None
                },
            ],
            "oldest first; the day before, a session ending at midnight and the next day are out"
        );
    }
}
