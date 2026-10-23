//! Read V1 (Windows) sessions into a [`FixtureDay`].
//!
//! V1 stores timestamps as TEXT `yyyy-MM-ddTHH:mm:ss.fffzzz`
//! (`SessionRepository.cs`); a session's local day is the date in that
//! timestamp's own offset.

use crate::fixtures::{FixtureDay, FixtureFrame, FixtureSession, FixtureTask, SCHEMA};
use crate::time::Millis;
use chrono::{DateTime, FixedOffset};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("sqlite: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("unreadable V1 timestamp {0:?}")]
    Timestamp(String),
    #[error("no sessions selected")]
    NoSessions,
    #[error("session {0} not found")]
    SessionNotFound(i64),
    #[error("sessions span several local days; export one day at a time")]
    MixedDays,
}

/// Open a V1 database read-only.
pub fn open_v1(path: &Path) -> Result<Connection, ImportError> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?)
}

/// V1's `yyyy-MM-ddTHH:mm:ss.fffzzz`.
const V1_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.3f%:z";

fn parse_ts(value: &str) -> Result<DateTime<FixedOffset>, ImportError> {
    DateTime::parse_from_str(value, V1_FORMAT)
        .or_else(|_| DateTime::parse_from_rfc3339(value))
        .map_err(|_| ImportError::Timestamp(value.to_string()))
}

fn ms(value: &str) -> Result<Millis, ImportError> {
    Ok(parse_ts(value)?.timestamp_millis())
}

fn split(value: &str, sep: char) -> Vec<String> {
    value
        .split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Read the given sessions, with their frames and timeline entries (no frame
/// image files), into one fixture day.
pub fn read_v1(conn: &Connection, session_ids: &[i64]) -> Result<FixtureDay, ImportError> {
    if session_ids.is_empty() {
        return Err(ImportError::NoSessions);
    }
    let mut sessions: Vec<(DateTime<FixedOffset>, FixtureSession)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &id in session_ids {
        if !seen.insert(id) {
            continue;
        }
        let row = conn
            .query_row(
                "SELECT started_at, ended_at, model, cost_usd, overview FROM sessions WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<f64>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?
            .ok_or(ImportError::SessionNotFound(id))?;
        let started = parse_ts(&row.0)?;
        let ended = row.1.as_deref().map(ms).transpose()?;
        sessions.push((
            started,
            FixtureSession {
                id,
                started_at_ms: started.timestamp_millis(),
                ended_at_ms: ended,
                model: row.2,
                cost_usd: row.3,
                overview: row.4,
            },
        ));
    }
    sessions.sort_by_key(|(_, s)| (s.started_at_ms, s.id));
    let first = sessions[0].0;
    if sessions
        .iter()
        .any(|(t, _)| t.date_naive() != first.date_naive())
    {
        return Err(ImportError::MixedDays);
    }

    let mut frames = Vec::new();
    let mut tasks = Vec::new();
    for (_, s) in &sessions {
        let mut stmt = conn.prepare(
            "SELECT captured_at, process_name, window_title FROM frames
             WHERE session_id = ?1 ORDER BY sequence, id",
        )?;
        let rows = stmt.query_map([s.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (at, app, window) = row?;
            frames.push(FixtureFrame {
                session_id: s.id,
                captured_at_ms: ms(&at)?,
                app,
                window,
            });
        }
        let mut stmt = conn.prepare(
            "SELECT started_at, ended_at, title, category, apps, details, confidence
             FROM timeline WHERE session_id = ?1 ORDER BY started_at, id",
        )?;
        let rows = stmt.query_map(params![s.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<f64>>(6)?,
            ))
        })?;
        for row in rows {
            let (start, end, title, category, apps, details, confidence) = row?;
            tasks.push(FixtureTask {
                session_id: s.id,
                start_ms: ms(&start)?,
                end_ms: ms(&end)?,
                title,
                category,
                apps: split(&apps, '|'),
                details: split(&details, '\n'),
                confidence,
            });
        }
    }

    Ok(FixtureDay {
        schema: SCHEMA,
        day: first.date_naive().format("%Y-%m-%d").to_string(),
        tz_offset_minutes: first.offset().local_minus_utc() / 60,
        sessions: sessions.into_iter().map(|(_, s)| s).collect(),
        frames,
        tasks,
        events: Vec::new(),
        projects: Vec::new(),
        yesterday_ref: None,
    })
}
