//! The `tasks` table: a session's merged pass-1 timeline (ruling R6).
//!
//! `merge_incremental` rewrites the whole timeline of a session after every
//! batch (entries join across batch boundaries), so the table is replaced
//! per session in one transaction rather than appended to.

use rusqlite::Connection;

use crate::llm::timeline::TimelineEntry;
use crate::store::{Store, StoreError};

/// Replaces every task of `session_id` with `entries`, in one transaction.
/// `batch_id` is left NULL: a merged entry can span batches.
pub fn replace_session_tasks(
    store: &Store,
    session_id: i64,
    entries: &[TimelineEntry],
) -> Result<(), StoreError> {
    let tx = store.conn().unchecked_transaction()?;
    replace_session_tasks_in(&tx, session_id, entries)?;
    tx.commit()?;
    Ok(())
}

/// The body of [`replace_session_tasks`] for a caller that already holds a
/// transaction (pass a `&Transaction`; it derefs to the connection), so the
/// replace commits or rolls back with the caller's other writes.
pub(crate) fn replace_session_tasks_in(
    conn: &Connection,
    session_id: i64,
    entries: &[TimelineEntry],
) -> Result<(), StoreError> {
    conn.execute("DELETE FROM tasks WHERE session_id = ?1", [session_id])?;
    {
        let mut insert = conn.prepare(
            "INSERT INTO tasks(session_id, started_at, ended_at, title, category, apps, details, confidence)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        for e in entries {
            insert.execute(rusqlite::params![
                session_id,
                e.start_ms,
                e.end_ms,
                e.title,
                e.category,
                json_list(&e.apps)?,
                json_list(&e.details)?,
                e.confidence,
            ])?;
        }
    }
    Ok(())
}

/// The tasks of `session_id`, ordered by start.
pub fn session_tasks(store: &Store, session_id: i64) -> Result<Vec<TimelineEntry>, StoreError> {
    session_tasks_in(store.conn(), session_id)
}

/// [`session_tasks`] on a connection or an open transaction.
pub(crate) fn session_tasks_in(
    conn: &Connection,
    session_id: i64,
) -> Result<Vec<TimelineEntry>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT started_at, ended_at, title, category, apps, details, confidence
         FROM tasks WHERE session_id = ?1 ORDER BY started_at, ended_at, id",
    )?;
    let rows = stmt
        .query_map([session_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<f64>>(6)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(
            |(start_ms, end_ms, title, category, apps, details, confidence)| {
                Ok(TimelineEntry {
                    start_ms,
                    end_ms,
                    title,
                    category,
                    apps: parse_list(&apps, "apps")?,
                    details: parse_list(&details, "details")?,
                    confidence,
                })
            },
        )
        .collect()
}

fn json_list(items: &[String]) -> Result<String, StoreError> {
    serde_json::to_string(items).map_err(|e| StoreError::Corrupt(format!("task list: {e}")))
}

fn parse_list(s: &str, what: &str) -> Result<Vec<String>, StoreError> {
    serde_json::from_str(s).map_err(|e| StoreError::Corrupt(format!("task {what}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        let s = Store::open_in_memory().unwrap();
        s.conn()
            .execute_batch(
                "INSERT INTO sessions(id, started_at, state) VALUES (1, 0, 'recording'), (2, 0, 'idle');",
            )
            .unwrap();
        s
    }

    fn entry(title: &str, start: i64, end: i64) -> TimelineEntry {
        TimelineEntry {
            start_ms: start,
            end_ms: end,
            title: title.into(),
            category: "Development".into(),
            apps: vec!["code".into()],
            details: vec!["d".into()],
            confidence: Some(0.8),
        }
    }

    #[test]
    fn replace_session_tasks_rewrites_only_that_session() {
        let s = store();
        replace_session_tasks(&s, 2, &[entry("other", 0, 5)]).unwrap();
        replace_session_tasks(&s, 1, &[entry("a", 10, 20), entry("b", 30, 40)]).unwrap();
        replace_session_tasks(&s, 1, &[entry("ab", 10, 40)]).unwrap();
        assert_eq!(session_tasks(&s, 1).unwrap(), vec![entry("ab", 10, 40)]);
        assert_eq!(session_tasks(&s, 2).unwrap(), vec![entry("other", 0, 5)]);
    }

    #[test]
    fn replace_session_tasks_rolls_back_on_failure() {
        let s = store();
        replace_session_tasks(&s, 1, &[entry("kept", 10, 20)]).unwrap();
        s.conn()
            .execute_batch(
                "CREATE TRIGGER boom BEFORE INSERT ON tasks WHEN NEW.title = 'boom'
                 BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )
            .unwrap();
        let err = replace_session_tasks(&s, 1, &[entry("new", 10, 20), entry("boom", 30, 40)]);
        assert!(err.is_err());
        assert_eq!(session_tasks(&s, 1).unwrap(), vec![entry("kept", 10, 20)]);
    }
}
