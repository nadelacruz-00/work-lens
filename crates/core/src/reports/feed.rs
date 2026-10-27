//! The activity feed: shell, manual and away rows of a day, newest first,
//! with runs of hidden rows folded. Hidden and away rows never carry a title
//! and hidden rows carry no app, so no DTO built from a [`FeedRow`] can leak
//! one.

use crate::events::HiddenReason;
use crate::rules::browser_title::{BrowserFamily, browser_family};
use crate::store::{Store, StoreError};
use crate::time::{DayRange, Millis};

/// Rows per feed page.
pub const FEED_PAGE: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedKind {
    /// A visible row with a kept frame.
    Captured,
    /// A visible row without one.
    Visible,
    Hidden,
    Away,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedRow {
    pub kind: FeedKind,
    pub event_id: i64,
    /// Start as shown: clipped to the day.
    pub started_at_ms: Millis,
    /// End as shown: clipped to the day; `None` while the row is open.
    pub ended_at_ms: Option<Millis>,
    /// The stored, unclipped start: with `event_id` the paging cursor.
    pub sort_ms: Millis,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub hidden_reason: Option<HiddenReason>,
    /// Rows folded into this one (1 when none).
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedPage {
    pub rows: Vec<FeedRow>,
    pub has_earlier: bool,
}

/// One page of the feed for `day`: shell, manual and away rows overlapping
/// it (browser-extension rows only annotate browser windows and are not
/// listed, as in `render_day`), newest first, starting before the `(started_at, id)` cursor `before`.
/// Consecutive hidden rows of one app and reason fold into one row. The page
/// holds at most `limit` rows; `has_earlier` says an older one exists, and
/// the next page starts before the last row's `(sort_ms, event_id)`. Rows
/// crossing midnight are clipped to the day for display.
pub fn feed(
    store: &Store,
    day: &DayRange,
    before: Option<(Millis, i64)>,
    limit: usize,
) -> Result<FeedPage, StoreError> {
    let mut stmt = store.conn().prepare(
        "SELECT e.id, e.started_at, e.ended_at, e.app_id, e.title, e.hidden, e.hidden_reason,
                e.afk, e.source,
                EXISTS(SELECT 1 FROM frames f
                       WHERE f.event_id = e.id AND f.state IN ('captured','uploaded','spilled'))
         FROM events e
         WHERE e.source IN ('shell','manual') AND e.started_at < ?2
               AND coalesce(e.ended_at, ?2) > ?1
               AND (e.started_at < ?3 OR (e.started_at = ?3 AND e.id < ?4))
         ORDER BY e.started_at DESC, e.id DESC",
    )?;
    let (before_ms, before_id) = before.unwrap_or((Millis::MAX, i64::MAX));
    let mut rows = stmt.query(rusqlite::params![
        day.start_ms,
        day.end_ms,
        before_ms,
        before_id
    ])?;
    let mut out: Vec<FeedRow> = Vec::new();
    // The fold key of the last row pushed (its stored app id), while it is hidden.
    let mut run_app: Option<Option<String>> = None;
    let mut has_earlier = false;
    while let Some(r) = rows.next()? {
        let hidden: bool = r.get(5)?;
        let afk: bool = r.get(7)?;
        let source: String = r.get(8)?;
        let kept_frame: bool = r.get(9)?;
        let stored_app: Option<String> = r.get(3)?;
        let reason = r
            .get::<_, Option<String>>(6)?
            .as_deref()
            .and_then(HiddenReason::parse);
        let reason = if hidden {
            Some(reason.unwrap_or(HiddenReason::HiddenApp))
        } else {
            None
        };
        let (kind, app_id, title) = if afk {
            (FeedKind::Away, None, None)
        } else if hidden {
            (FeedKind::Hidden, None, None)
        } else if source == "manual" {
            (FeedKind::Manual, None, r.get(4)?)
        } else if kept_frame {
            (FeedKind::Captured, stored_app.clone(), r.get(4)?)
        } else {
            (FeedKind::Visible, stored_app.clone(), r.get(4)?)
        };
        let started: Millis = r.get(1)?;
        if kind == FeedKind::Hidden
            && let Some(last) = out.last_mut()
            && last.kind == FeedKind::Hidden
            && last.hidden_reason == reason
            && run_app.as_ref() == Some(&stored_app)
        {
            // The fold pages from its oldest row.
            last.started_at_ms = started;
            last.sort_ms = started;
            last.event_id = r.get(0)?;
            last.count += 1;
            continue;
        }
        if out.len() == limit {
            has_earlier = true;
            break;
        }
        run_app = (kind == FeedKind::Hidden).then_some(stored_app);
        out.push(FeedRow {
            kind,
            event_id: r.get(0)?,
            started_at_ms: started,
            ended_at_ms: r.get(2)?,
            sort_ms: started,
            app_id,
            title,
            hidden_reason: reason,
            count: 1,
        });
    }
    for r in &mut out {
        r.started_at_ms = r.started_at_ms.max(day.start_ms);
        r.ended_at_ms = r.ended_at_ms.map(|e| e.min(day.end_ms));
    }
    Ok(FeedPage {
        rows: out,
        has_earlier,
    })
}

/// A short name for an application id: a browser's display name, else the
/// last dot-separated segment with its first letter upper-cased
/// (`org.gnome.Nautilus` is "Nautilus").
pub fn app_label(app_id: &str) -> String {
    if let Some(family) = browser_family(app_id) {
        return match family {
            BrowserFamily::Firefox => "Firefox",
            BrowserFamily::Zen => "Zen",
            BrowserFamily::LibreWolf => "LibreWolf",
            BrowserFamily::Waterfox => "Waterfox",
            BrowserFamily::Floorp => "Floorp",
            BrowserFamily::Chromium => "Chromium",
            BrowserFamily::Chrome => "Chrome",
            BrowserFamily::Brave => "Brave",
            BrowserFamily::Vivaldi => "Vivaldi",
            BrowserFamily::Edge => "Edge",
            BrowserFamily::Opera => "Opera",
        }
        .to_owned();
    }
    let segment = match app_id.rsplit('.').next() {
        Some(s) if !s.is_empty() => s,
        _ => app_id,
    };
    let mut chars = segment.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedBatch {
    pub batch_id: i64,
    pub ordinal: u32,
    pub frames: usize,
}

/// The `failed_permanent` batches opened on `day` that still hold spilled
/// frames, numbered by their position among their session's batches
/// (`opened_at`, 1-based), oldest first.
pub fn failed_permanent_batches(
    store: &Store,
    day: &DayRange,
) -> Result<Vec<FailedBatch>, StoreError> {
    let mut stmt = store.conn().prepare(
        "SELECT b.id,
                (SELECT count(*) FROM batches o
                 WHERE o.session_id = b.session_id
                   AND (o.opened_at < b.opened_at OR (o.opened_at = b.opened_at AND o.id <= b.id))),
                (SELECT count(*) FROM frames f WHERE f.batch_id = b.id AND f.state = 'spilled')
         FROM batches b
         WHERE b.state = 'failed_permanent' AND b.opened_at >= ?1 AND b.opened_at < ?2
         ORDER BY b.opened_at, b.id",
    )?;
    let rows = stmt.query_map([day.start_ms, day.end_ms], |r| {
        Ok(FailedBatch {
            batch_id: r.get(0)?,
            ordinal: r.get(1)?,
            frames: r.get::<_, i64>(2)? as usize,
        })
    })?;
    let mut out = Vec::new();
    for b in rows {
        let b = b?;
        if b.frames > 0 {
            out.push(b);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    const D: Millis = 1_800_000_000_000 - 1_800_000_000_000 % 86_400_000;
    const H: Millis = 3_600_000;
    const MIN: Millis = 60_000;

    fn day() -> DayRange {
        DayRange {
            day: chrono::NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
            start_ms: D,
            end_ms: D + 24 * H,
        }
    }

    fn row(
        store: &Store,
        source: &str,
        app: Option<&str>,
        title: Option<&str>,
        start: Millis,
        end: Option<Millis>,
    ) -> i64 {
        store
            .conn()
            .execute(
                "INSERT INTO events (source, app_id, title, started_at, ended_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![source, app, title, start, end],
            )
            .unwrap();
        store.conn().last_insert_rowid()
    }

    fn hidden(
        store: &Store,
        app: Option<&str>,
        reason: &str,
        start: Millis,
        end: Option<Millis>,
    ) -> i64 {
        store
            .conn()
            .execute(
                "INSERT INTO events (source, app_id, started_at, ended_at, hidden, hidden_reason)
                 VALUES ('shell', ?1, ?2, ?3, 1, ?4)",
                params![app, start, end, reason],
            )
            .unwrap();
        store.conn().last_insert_rowid()
    }

    fn away(store: &Store, start: Millis, end: Option<Millis>) -> i64 {
        store
            .conn()
            .execute(
                "INSERT INTO events (source, app_id, title, started_at, ended_at, afk, afk_reason)
                 VALUES ('shell', 'locked.app', 'Away secret', ?1, ?2, 1, 'idle')",
                params![start, end],
            )
            .unwrap();
        store.conn().last_insert_rowid()
    }

    fn frame(store: &Store, event: i64, state: &str, at: Millis) {
        store
            .conn()
            .execute(
                "INSERT INTO frames (event_id, captured_at, dhash, state) VALUES (?1, ?2, 0, ?3)",
                params![event, at, state],
            )
            .unwrap();
    }

    #[test]
    fn feed_is_newest_first_and_paged() {
        let store = Store::open_in_memory().unwrap();
        for i in 0..250 {
            row(
                &store,
                "shell",
                Some("code"),
                Some("t"),
                D + i * MIN,
                Some(D + i * MIN + 30_000),
            );
        }
        let first = feed(&store, &day(), None, FEED_PAGE).unwrap();
        assert_eq!(first.rows.len(), 200);
        assert!(first.has_earlier);
        assert_eq!(first.rows[0].started_at_ms, D + 249 * MIN);
        assert_eq!(first.rows[199].started_at_ms, D + 50 * MIN);
        let last = first.rows.last().unwrap();
        let rest = feed(
            &store,
            &day(),
            Some((last.sort_ms, last.event_id)),
            FEED_PAGE,
        )
        .unwrap();
        assert_eq!(rest.rows.len(), 50);
        assert!(!rest.has_earlier);
        assert_eq!(rest.rows[0].started_at_ms, D + 49 * MIN);
        assert_eq!(rest.rows[49].started_at_ms, D);
    }

    #[test]
    fn consecutive_hidden_rows_of_one_app_fold() {
        let store = Store::open_in_memory().unwrap();
        // Oldest first: three folds, a visible row breaks, another reason, another app.
        hidden(&store, Some("a"), "hidden_app", D, Some(D + MIN));
        hidden(&store, Some("a"), "hidden_app", D + MIN, Some(D + 2 * MIN));
        hidden(
            &store,
            Some("a"),
            "hidden_app",
            D + 2 * MIN,
            Some(D + 3 * MIN),
        );
        row(
            &store,
            "shell",
            Some("code"),
            Some("t"),
            D + 3 * MIN,
            Some(D + 4 * MIN),
        );
        hidden(
            &store,
            Some("a"),
            "hidden_app",
            D + 4 * MIN,
            Some(D + 5 * MIN),
        );
        hidden(
            &store,
            Some("a"),
            "not_approved",
            D + 5 * MIN,
            Some(D + 6 * MIN),
        );
        hidden(
            &store,
            Some("b"),
            "not_approved",
            D + 6 * MIN,
            Some(D + 7 * MIN),
        );
        let rows = feed(&store, &day(), None, FEED_PAGE).unwrap().rows;
        let shape: Vec<(FeedKind, u32)> = rows.iter().map(|r| (r.kind, r.count)).collect();
        assert_eq!(
            shape,
            vec![
                (FeedKind::Hidden, 1),
                (FeedKind::Hidden, 1),
                (FeedKind::Hidden, 1),
                (FeedKind::Visible, 1),
                (FeedKind::Hidden, 3),
            ]
        );
        let folded = &rows[4];
        assert_eq!(folded.started_at_ms, D);
        assert_eq!(folded.ended_at_ms, Some(D + 3 * MIN));
        assert_eq!(folded.hidden_reason, Some(HiddenReason::HiddenApp));
    }

    #[test]
    fn hidden_and_away_rows_carry_no_title_and_browser_rows_are_absent() {
        let store = Store::open_in_memory().unwrap();
        hidden(&store, Some("secret.app"), "hidden_app", D, Some(D + MIN));
        away(&store, D + MIN, Some(D + 2 * MIN));
        row(
            &store,
            "browser",
            Some("firefox"),
            Some("tab"),
            D + 2 * MIN,
            None,
        );
        row(
            &store,
            "manual",
            None,
            Some("Offline thing"),
            D + 3 * MIN,
            Some(D + 4 * MIN),
        );
        let rows = feed(&store, &day(), None, FEED_PAGE).unwrap().rows;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].kind, FeedKind::Manual);
        assert_eq!(rows[0].title.as_deref(), Some("Offline thing"));
        assert_eq!(rows[1].kind, FeedKind::Away);
        assert_eq!(rows[2].kind, FeedKind::Hidden);
        for r in &rows[1..] {
            assert_eq!(r.title, None);
            assert_eq!(r.app_id, None, "hidden and away rows carry no app");
        }
    }

    #[test]
    fn captured_means_a_kept_frame() {
        let store = Store::open_in_memory().unwrap();
        let purged = row(&store, "shell", Some("code"), Some("a"), D, Some(D + MIN));
        frame(&store, purged, "purged", D + 1);
        let kept = row(
            &store,
            "shell",
            Some("code"),
            Some("b"),
            D + MIN,
            Some(D + 2 * MIN),
        );
        frame(&store, kept, "purged", D + MIN + 1);
        frame(&store, kept, "uploaded", D + MIN + 2);
        let spilled = row(
            &store,
            "shell",
            Some("code"),
            Some("c"),
            D + 2 * MIN,
            Some(D + 3 * MIN),
        );
        frame(&store, spilled, "spilled", D + 2 * MIN + 1);
        let fresh = row(&store, "shell", Some("code"), Some("d"), D + 3 * MIN, None);
        frame(&store, fresh, "captured", D + 3 * MIN + 1);
        let kinds: Vec<FeedKind> = feed(&store, &day(), None, FEED_PAGE)
            .unwrap()
            .rows
            .iter()
            .map(|r| r.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                FeedKind::Captured,
                FeedKind::Captured,
                FeedKind::Captured,
                FeedKind::Visible
            ]
        );
    }

    #[test]
    fn rows_across_midnight_are_clipped_to_the_day() {
        let store = Store::open_in_memory().unwrap();
        // Started before the day, ended inside it.
        row(
            &store,
            "shell",
            Some("code"),
            Some("a"),
            D - 2 * H,
            Some(D + H),
        );
        // Open, started before the day.
        let open = row(&store, "shell", Some("code"), Some("b"), D + H, None);
        // Started inside the day, ended after it.
        let late = row(
            &store,
            "shell",
            Some("code"),
            Some("c"),
            D + 23 * H,
            Some(D + 26 * H),
        );
        let rows = feed(&store, &day(), None, FEED_PAGE).unwrap().rows;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].event_id, late);
        assert_eq!(rows[0].ended_at_ms, Some(D + 24 * H));
        assert_eq!(rows[1].event_id, open);
        assert_eq!(rows[1].ended_at_ms, None);
        assert_eq!(rows[2].started_at_ms, D, "start clipped to the day");
        assert_eq!(
            rows[2].sort_ms,
            D - 2 * H,
            "the cursor keeps the stored start"
        );
        assert_eq!(rows[2].ended_at_ms, Some(D + H));
        // An open row that began yesterday starts at the day's start.
        let store = Store::open_in_memory().unwrap();
        row(&store, "shell", Some("code"), Some("d"), D - H, None);
        let rows = feed(&store, &day(), None, FEED_PAGE).unwrap().rows;
        assert_eq!((rows[0].started_at_ms, rows[0].ended_at_ms), (D, None));
    }

    #[test]
    fn paging_does_not_drop_rows_that_share_a_start() {
        let store = Store::open_in_memory().unwrap();
        for i in 0..5 {
            row(
                &store,
                "shell",
                Some("code"),
                Some(&format!("t{i}")),
                D + MIN,
                Some(D + 2 * MIN),
            );
        }
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let page = feed(&store, &day(), cursor, 2).unwrap();
            seen.extend(page.rows.iter().map(|r| r.event_id));
            if !page.has_earlier {
                break;
            }
            let last = page.rows.last().unwrap();
            cursor = Some((last.sort_ms, last.event_id));
        }
        assert_eq!(seen, vec![5, 4, 3, 2, 1]);
    }

    #[test]
    fn a_folded_row_pages_from_its_oldest_row() {
        let store = Store::open_in_memory().unwrap();
        for i in 0..3 {
            hidden(
                &store,
                Some("a"),
                "hidden_app",
                D + i * MIN,
                Some(D + (i + 1) * MIN),
            );
        }
        row(
            &store,
            "shell",
            Some("code"),
            Some("t"),
            D + 3 * MIN,
            Some(D + 4 * MIN),
        );
        let page = feed(&store, &day(), None, 2).unwrap();
        assert_eq!(page.rows.len(), 2);
        assert!(!page.has_earlier, "the fold is one row");
        let fold = &page.rows[1];
        assert_eq!((fold.count, fold.event_id, fold.sort_ms), (3, 1, D));
    }

    #[test]
    fn app_labels() {
        assert_eq!(app_label("org.gnome.Nautilus"), "Nautilus");
        assert_eq!(app_label("firefox"), "Firefox");
        assert_eq!(app_label("zen"), "Zen");
        assert_eq!(app_label("org.mozilla.firefox"), "Firefox");
        assert_eq!(app_label("google-chrome"), "Chrome");
        assert_eq!(app_label("code"), "Code");
        assert_eq!(app_label("zenity"), "Zenity");
        assert_eq!(app_label("weird."), "Weird.");
        assert_eq!(app_label(""), "");
    }

    #[test]
    fn failed_permanent_batches_number_by_session_order() {
        let store = Store::open_in_memory().unwrap();
        let c = store.conn();
        c.execute_batch(
            "INSERT INTO sessions (id, started_at, state) VALUES (1, 0, 'idle'), (2, 0, 'idle');",
        )
        .unwrap();
        let batch = |id: i64, session: i64, state: &str, opened: Millis| {
            c.execute(
                "INSERT INTO batches (id, session_id, state, opened_at) VALUES (?1, ?2, ?3, ?4)",
                params![id, session, state, opened],
            )
            .unwrap();
        };
        let ev = row(&store, "shell", Some("code"), Some("a"), D, None);
        // Session 1: done, failed_permanent (2nd), failed_permanent (3rd, no frames left).
        batch(10, 1, "done", D + MIN);
        batch(11, 1, "failed_permanent", D + 2 * MIN);
        batch(12, 1, "failed_permanent", D + 3 * MIN);
        // Session 2: numbered among all its batches, other days' included.
        batch(20, 2, "failed_permanent", D + 10 * MIN);
        // A failed (retryable) batch is not listed; another day's is not either.
        batch(21, 2, "failed", D + 11 * MIN);
        batch(22, 2, "failed_permanent", D - H);
        let spill = |batch: i64, state: &str| {
            c.execute(
                "INSERT INTO frames (event_id, batch_id, captured_at, dhash, state) VALUES (?1, ?2, ?3, 0, ?4)",
                params![ev, batch, D, state],
            )
            .unwrap();
        };
        for _ in 0..3 {
            spill(11, "spilled");
        }
        spill(11, "purged");
        spill(20, "spilled");
        spill(22, "spilled");
        assert_eq!(
            failed_permanent_batches(&store, &day()).unwrap(),
            vec![
                FailedBatch {
                    batch_id: 11,
                    ordinal: 2,
                    frames: 3
                },
                FailedBatch {
                    batch_id: 20,
                    ordinal: 2,
                    frames: 1
                },
            ]
        );
    }

    #[test]
    fn hidden_reasons_fixture_matches_the_enum() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/ipc/hidden_reasons.json"
        );
        let text = std::fs::read_to_string(path).unwrap();
        let ids: Vec<String> = serde_json::from_str(&text).unwrap();
        let all: Vec<String> = HiddenReason::ALL
            .iter()
            .map(|r| r.as_str().to_owned())
            .collect();
        assert_eq!(ids, all);
        for id in &ids {
            assert_eq!(
                HiddenReason::parse(id).map(HiddenReason::as_str),
                Some(id.as_str())
            );
        }
        assert_eq!(HiddenReason::parse("nope"), None);
    }
}
