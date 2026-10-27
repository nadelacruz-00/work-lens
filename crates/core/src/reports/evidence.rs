//! The header's evidence line: what the newest shell row says about capture.

use rusqlite::OptionalExtension;

use crate::events::HiddenReason;
use crate::store::{Store, StoreError};
use crate::time::Millis;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evidence {
    Nothing,
    Waiting,
    Captured {
        at_ms: Millis,
        app_id: Option<String>,
        profile: Option<String>,
    },
    Hidden {
        reason: HiddenReason,
    },
    Away {
        since_ms: Millis,
    },
}

/// The newest shell (or away) row started at or before `now_ms` decides:
/// away, hidden with its reason, captured (the newest kept frame, with the
/// profile of the browser row open then) or waiting for a first frame.
pub fn evidence(store: &Store, now_ms: Millis) -> Result<Evidence, StoreError> {
    let conn = store.conn();
    let row = conn
        .query_row(
            "SELECT id, started_at, app_id, hidden, hidden_reason, afk FROM events
             WHERE source = 'shell' AND started_at <= ?1
             ORDER BY started_at DESC, id DESC LIMIT 1",
            [now_ms],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Millis>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, bool>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((id, started, app_id, hidden, reason, afk)) = row else {
        return Ok(Evidence::Nothing);
    };
    if afk {
        return Ok(Evidence::Away { since_ms: started });
    }
    if hidden {
        let reason = reason
            .as_deref()
            .and_then(HiddenReason::parse)
            .unwrap_or(HiddenReason::HiddenApp);
        return Ok(Evidence::Hidden { reason });
    }
    let frame: Option<Millis> = conn.query_row(
        "SELECT max(captured_at) FROM frames
         WHERE event_id = ?1 AND state IN ('captured','uploaded','spilled')",
        [id],
        |r| r.get(0),
    )?;
    let Some(at_ms) = frame else {
        return Ok(Evidence::Waiting);
    };
    let profile: Option<String> = conn
        .query_row(
            "SELECT profile FROM events
             WHERE source = 'browser' AND profile IS NOT NULL AND started_at <= ?1
                   AND (ended_at IS NULL OR ended_at > ?1)
             ORDER BY started_at DESC, id DESC LIMIT 1",
            [at_ms],
            |r| r.get(0),
        )
        .optional()?;
    Ok(Evidence::Captured {
        at_ms,
        app_id,
        profile,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    const T: Millis = 1_800_000_000_000;
    const MIN: Millis = 60_000;

    fn insert(store: &Store, sql: &str, p: impl rusqlite::Params) -> i64 {
        store.conn().execute(sql, p).unwrap();
        store.conn().last_insert_rowid()
    }

    fn shell(store: &Store, app: &str, start: Millis) -> i64 {
        insert(
            store,
            "INSERT INTO events (source, app_id, title, started_at) VALUES ('shell', ?1, 't', ?2)",
            params![app, start],
        )
    }

    fn frame(store: &Store, event: i64, state: &str, at: Millis) {
        insert(
            store,
            "INSERT INTO frames (event_id, captured_at, dhash, state) VALUES (?1, ?2, 0, ?3)",
            params![event, at, state],
        );
    }

    #[test]
    fn evidence_cases() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(evidence(&store, T).unwrap(), Evidence::Nothing);

        // Visible without frames: waiting. A later (future) row is ignored.
        let ev = shell(&store, "firefox", T - 10 * MIN);
        shell(&store, "future", T + MIN);
        assert_eq!(evidence(&store, T).unwrap(), Evidence::Waiting);

        // A purged frame is not evidence.
        frame(&store, ev, "purged", T - 9 * MIN);
        assert_eq!(evidence(&store, T).unwrap(), Evidence::Waiting);

        // Captured, with the work profile of the browser row open at the frame.
        insert(
            &store,
            "INSERT INTO events (source, app_id, url, profile, browser, started_at, ended_at)
             VALUES ('browser', 'firefox', NULL, 'Work', 'firefox', ?1, ?2)",
            params![T - 9 * MIN, T - 6 * MIN],
        );
        frame(&store, ev, "uploaded", T - 8 * MIN);
        frame(&store, ev, "captured", T - 5 * MIN); // browser row closed by then
        let got = evidence(&store, T).unwrap();
        assert_eq!(
            got,
            Evidence::Captured {
                at_ms: T - 5 * MIN,
                app_id: Some("firefox".into()),
                profile: None
            }
        );
        frame(&store, ev, "spilled", T - 7 * MIN);
        // Newest frame is still T-5; make a newer frame inside the browser row's life instead.
        let ev2 = shell(&store, "zen", T - 4 * MIN);
        insert(
            &store,
            "INSERT INTO events (source, app_id, profile, browser, started_at) VALUES ('browser', 'zen', 'Work', 'zen', ?1)",
            params![T - 4 * MIN],
        );
        frame(&store, ev2, "captured", T - 3 * MIN);
        assert_eq!(
            evidence(&store, T).unwrap(),
            Evidence::Captured {
                at_ms: T - 3 * MIN,
                app_id: Some("zen".into()),
                profile: Some("Work".into())
            }
        );

        // Each hidden reason, newest row wins.
        for (i, reason) in HiddenReason::ALL.iter().enumerate() {
            insert(
                &store,
                "INSERT INTO events (source, started_at, hidden, hidden_reason) VALUES ('shell', ?1, 1, ?2)",
                params![T - 2 * MIN + i as i64, reason.as_str()],
            );
            assert_eq!(
                evidence(&store, T).unwrap(),
                Evidence::Hidden { reason: *reason }
            );
        }
        // Hidden with no reason stored reads as hidden_app.
        insert(
            &store,
            "INSERT INTO events (source, started_at, hidden) VALUES ('shell', ?1, 1)",
            params![T - MIN],
        );
        assert_eq!(
            evidence(&store, T).unwrap(),
            Evidence::Hidden {
                reason: HiddenReason::HiddenApp
            }
        );

        // Away, and a manual row never counts.
        insert(
            &store,
            "INSERT INTO events (source, started_at, afk, afk_reason) VALUES ('shell', ?1, 1, 'locked')",
            params![T - 30_000],
        );
        insert(
            &store,
            "INSERT INTO events (source, title, started_at, ended_at) VALUES ('manual', 'x', ?1, ?2)",
            params![T - 10_000, T],
        );
        assert_eq!(
            evidence(&store, T).unwrap(),
            Evidence::Away {
                since_ms: T - 30_000
            }
        );
    }
}
