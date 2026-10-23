//! Event log: turns window-focus changes and manual tasks into `events` rows.
//!
//! Core never touches the OS; callers hand in [`ShellFocus`] values.

use std::sync::Arc;

use chrono::{DateTime, FixedOffset, NaiveDate};
use rusqlite::{OptionalExtension, params};

use crate::store::{Store, StoreError};
use crate::time::{Clock, DayRange, Millis};

/// WorkLens's own application id; always hidden with reason `self`.
pub const OWN_APP_ID: &str = "com.nadelacruz.worklens";
/// Stored titles are cut to this many bytes (on a char boundary).
pub const MAX_TITLE_BYTES: usize = 1024;
/// Manual task bounds in minutes.
pub const MAX_MANUAL_MINUTES: u32 = 1440;

/// Why an event is hidden; maps onto the `events.hidden_reason` CHECK values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiddenReason {
    NoWorkSignal,
    NotApproved,
    HiddenApp,
    HelperOffline,
    SelfApp,
}

impl HiddenReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoWorkSignal => "no_work_signal",
            Self::NotApproved => "not_approved",
            Self::HiddenApp => "hidden_app",
            Self::HelperOffline => "helper_offline",
            Self::SelfApp => "self",
        }
    }
}

/// A window-focus change as seen by the shell, in core's own terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellFocus {
    pub wm_class: Option<String>,
    pub title: Option<String>,
    pub window_id: Option<u64>,
    pub hidden: bool,
    /// Caller-given reason when `hidden`; defaults to `hidden_app`.
    pub hidden_reason: Option<HiddenReason>,
    pub ts_ms: Millis,
}

impl ShellFocus {
    /// Lossy-decode raw title bytes; the flag is true when bytes were replaced.
    pub fn title_from_bytes(bytes: &[u8]) -> (String, bool) {
        match String::from_utf8_lossy(bytes) {
            std::borrow::Cow::Borrowed(s) => (s.to_owned(), false),
            std::borrow::Cow::Owned(s) => {
                tracing::warn!(len = bytes.len(), "focus title was not valid UTF-8");
                (s, true)
            }
        }
    }
}

/// What an `on_shell_focus` call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusOutcome {
    /// A new row was opened; `closed` is the previous open row, if any.
    Opened { event_id: i64, closed: Option<i64> },
    /// Same window and title as the open row: it stays open, no new row.
    Extended { event_id: i64 },
    /// No window focused: the open row (if any) was closed, nothing opened.
    NoFocus { closed: Option<i64> },
    /// An AFK gap is open (locked, idle or asleep): the focus is not work
    /// time and nothing was written. The next focus after a resume signal
    /// opens normally.
    Ignored,
}

/// Session-level signals from the shell/OS, in core's own terms. Idle
/// detection (the 5-minute threshold) lives in the extension; core only
/// receives the resulting signals and has no threshold of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionSignal {
    Locked,
    Unlocked,
    Idle,
    Active,
    Sleep,
    Wake,
}

/// What an `on_session` call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionOutcome {
    /// The open work row (if any) was closed and an AFK gap opened.
    GapOpened { event_id: i64, closed: Option<i64> },
    /// The open AFK gap was closed; nothing was reopened.
    GapClosed { event_id: i64 },
    /// Repeated away signal, or a resume with no gap open.
    Unchanged,
}

#[derive(Debug, thiserror::Error)]
pub enum EventError {
    #[error("{0}")]
    Validation(&'static str),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for EventError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e.into())
    }
}

/// Truncate to at most `max` bytes without splitting a character.
pub fn truncate_utf8(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

struct OpenRow {
    id: i64,
    started_at: Millis,
    window_id: Option<u64>,
    app_id: Option<String>,
    title: Option<String>,
    hidden: bool,
    reason: Option<String>,
}

/// The planned row for a focus change.
struct Planned {
    app_id: Option<String>,
    title: Option<String>,
    hidden: bool,
    reason: Option<&'static str>,
}

/// Writes focus changes and manual tasks to the `events` table.
pub struct EventLog {
    clock: Arc<dyn Clock>,
    /// Window id of the open shell row; the schema has no column for it.
    open_window: Option<(i64, Option<u64>)>,
}

impl EventLog {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            open_window: None,
        }
    }

    /// Apply a focus change: close the open shell event and open a new one,
    /// or extend the open one when nothing changed.
    pub fn on_shell_focus(
        &mut self,
        store: &Store,
        f: &ShellFocus,
    ) -> Result<FocusOutcome, EventError> {
        let class = f
            .wm_class
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty());
        let is_self = class == Some(OWN_APP_ID);

        // While an AFK gap is open, focus changes are not work time.
        if self.open_gap(store)?.is_some() {
            return Ok(FocusOutcome::Ignored);
        }

        // R1: nothing focused (desktop/overview) closes the open row only.
        if class.is_none() && f.window_id.is_none() && !f.hidden {
            let closed = self.close_open_shell(store, f.ts_ms)?;
            return Ok(FocusOutcome::NoFocus { closed });
        }

        let plan = if is_self {
            Planned {
                app_id: None,
                title: None,
                hidden: true,
                reason: Some(HiddenReason::SelfApp.as_str()),
            }
        } else if f.hidden {
            let reason = f.hidden_reason.unwrap_or(HiddenReason::HiddenApp);
            Planned {
                app_id: None,
                title: None,
                hidden: true,
                reason: Some(reason.as_str()),
            }
        } else {
            let title = f
                .title
                .as_deref()
                .map(|t| truncate_utf8(t, MAX_TITLE_BYTES))
                .filter(|t| !t.is_empty())
                .map(str::to_owned);
            Planned {
                app_id: Some(class.unwrap_or("unknown").to_owned()),
                title,
                hidden: false,
                reason: None,
            }
        };

        let open = self.open_shell_row(store)?;
        if let Some(o) = &open
            && o.window_id == f.window_id
            && o.app_id == plan.app_id
            && o.title == plan.title
            && o.hidden == plan.hidden
            && o.reason.as_deref() == plan.reason
        {
            return Ok(FocusOutcome::Extended { event_id: o.id });
        }

        // Close the previous row and open the new one at the same instant
        // (clamped for stale signals), atomically.
        let tx = store.conn().unchecked_transaction()?;
        let (closed, at) = match &open {
            Some(o) => {
                let at = self.clamp_to(o, f.ts_ms);
                tx.execute(
                    "UPDATE events SET ended_at = ?1 WHERE id = ?2",
                    params![at, o.id],
                )?;
                (Some(o.id), at)
            }
            None => (None, f.ts_ms),
        };
        tx.execute(
            "INSERT INTO events (source, app_id, title, started_at, hidden, hidden_reason)
             VALUES ('shell', ?1, ?2, ?3, ?4, ?5)",
            params![plan.app_id, plan.title, at, plan.hidden, plan.reason],
        )?;
        let event_id = tx.last_insert_rowid();
        tx.commit()?;
        self.open_window = Some((event_id, f.window_id));
        Ok(FocusOutcome::Opened { event_id, closed })
    }

    /// Apply a lock/idle/sleep signal at `ts_ms`. Locked, Idle and Sleep close
    /// the open work row and open an `afk = 1` gap (a repeat while a gap is
    /// open changes nothing); Unlocked, Active and Wake close the gap and
    /// reopen nothing, so the next focus starts work time again. Any resume
    /// signal ends the gap, whichever away signal started it.
    pub fn on_session(
        &mut self,
        store: &Store,
        signal: SessionSignal,
        ts_ms: Millis,
    ) -> Result<SessionOutcome, EventError> {
        let away = matches!(
            signal,
            SessionSignal::Locked | SessionSignal::Idle | SessionSignal::Sleep
        );
        let gap = self.open_gap(store)?;
        if away {
            if gap.is_some() {
                return Ok(SessionOutcome::Unchanged);
            }
            let open = self.open_shell_row(store)?;
            let tx = store.conn().unchecked_transaction()?;
            let (closed, at) = match &open {
                Some(o) => {
                    let at = self.clamp_to(o, ts_ms);
                    tx.execute(
                        "UPDATE events SET ended_at = ?1 WHERE id = ?2",
                        params![at, o.id],
                    )?;
                    (Some(o.id), at)
                }
                None => (None, ts_ms),
            };
            tx.execute(
                "INSERT INTO events (source, started_at, afk) VALUES ('shell', ?1, 1)",
                params![at],
            )?;
            let event_id = tx.last_insert_rowid();
            tx.commit()?;
            self.open_window = None;
            Ok(SessionOutcome::GapOpened { event_id, closed })
        } else {
            let Some((id, started)) = gap else {
                return Ok(SessionOutcome::Unchanged);
            };
            store.conn().execute(
                "UPDATE events SET ended_at = ?1 WHERE id = ?2",
                params![ts_ms.max(started), id],
            )?;
            Ok(SessionOutcome::GapClosed { event_id: id })
        }
    }

    /// The open AFK gap, as `(id, started_at)`.
    fn open_gap(&self, store: &Store) -> Result<Option<(i64, Millis)>, EventError> {
        Ok(store
            .conn()
            .query_row(
                "SELECT id, started_at FROM events
                 WHERE source = 'shell' AND afk = 1 AND ended_at IS NULL
                 ORDER BY started_at DESC, id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Insert a manual task placed on `day`, starting at `at` (or at the day's
    /// start when `at` falls outside `day`) and lasting `minutes`.
    pub fn add_manual_task(
        &mut self,
        store: &Store,
        title: &str,
        minutes: u32,
        day: &DayRange,
        at: Millis,
    ) -> Result<i64, EventError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(EventError::Validation("Give the task a name"));
        }
        if !(1..=MAX_MANUAL_MINUTES).contains(&minutes) {
            return Err(EventError::Validation("1 to 1,440 minutes"));
        }
        let title = truncate_utf8(title, MAX_TITLE_BYTES);
        let len = i64::from(minutes) * 60_000;
        let mut start = if day.contains(at) { at } else { day.start_ms };
        if start + len > day.end_ms {
            start = day.start_ms.max(day.end_ms - len);
        }
        let end = start + len;
        store.conn().execute(
            "INSERT INTO events (source, title, started_at, ended_at) VALUES ('manual', ?1, ?2, ?3)",
            params![title, start, end],
        )?;
        Ok(store.conn().last_insert_rowid())
    }

    /// Close every open event at `at_ms` (never before its own start).
    pub fn close_open(&mut self, store: &Store, at_ms: Millis) -> Result<usize, EventError> {
        Ok(store.conn().execute(
            "UPDATE events SET ended_at = max(?1, started_at) WHERE ended_at IS NULL",
            params![at_ms],
        )?)
    }

    fn close_open_shell(&self, store: &Store, ts: Millis) -> Result<Option<i64>, EventError> {
        match self.open_shell_row(store)? {
            Some(o) => {
                self.close_row(store, &o, ts)?;
                Ok(Some(o.id))
            }
            None => Ok(None),
        }
    }

    /// A signal older than the open row's start (the window was already
    /// closed) is handled at receipt time instead, never before that start.
    fn clamp_to(&self, o: &OpenRow, ts: Millis) -> Millis {
        if ts < o.started_at {
            self.clock.now_ms().max(o.started_at)
        } else {
            ts
        }
    }

    fn close_row(&self, store: &Store, o: &OpenRow, ts: Millis) -> Result<(), EventError> {
        store.conn().execute(
            "UPDATE events SET ended_at = ?1 WHERE id = ?2",
            params![self.clamp_to(o, ts), o.id],
        )?;
        Ok(())
    }

    fn open_shell_row(&self, store: &Store) -> Result<Option<OpenRow>, EventError> {
        let row = store
            .conn()
            .query_row(
                "SELECT id, started_at, app_id, title, hidden, hidden_reason
                 FROM events WHERE source = 'shell' AND afk = 0 AND ended_at IS NULL
                 ORDER BY started_at DESC, id DESC LIMIT 1",
                [],
                |r| {
                    Ok(OpenRow {
                        id: r.get(0)?,
                        started_at: r.get(1)?,
                        window_id: None,
                        app_id: r.get(2)?,
                        title: r.get(3)?,
                        hidden: r.get(4)?,
                        reason: r.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(row.map(|mut o| {
            if let Some((id, w)) = self.open_window
                && id == o.id
            {
                o.window_id = w;
            }
            o
        }))
    }
}

/// One printable line of a day's timeline.
fn timeline_line(
    r: (
        Millis,
        Option<Millis>,
        i64,
        i64,
        String,
        Option<String>,
        Option<String>,
    ),
    day: &DayRange,
    now: Millis,
    offset: FixedOffset,
) -> String {
    let (start, end, hidden, afk, source, app, title) = r;
    let end = end.unwrap_or(now);
    let hhmm = |ms: Millis| {
        DateTime::from_timestamp_millis(ms.clamp(day.start_ms, day.end_ms))
            .unwrap_or(DateTime::UNIX_EPOCH)
            .with_timezone(&offset)
            .format("%H:%M")
            .to_string()
    };
    let label = if afk != 0 {
        "Away".to_owned()
    } else if hidden != 0 {
        "Hidden".to_owned()
    } else if source == "manual" {
        "Manual".to_owned()
    } else {
        app.unwrap_or_else(|| "unknown".to_owned())
    };
    let title = if hidden != 0 || afk != 0 {
        String::new()
    } else {
        title.unwrap_or_default()
    };
    format!("{}\u{2013}{}  {label}  {title}\n", hhmm(start), hhmm(end))
}

/// Render `day` (local to `tz_offset_minutes` east of UTC; today when `None`)
/// as `HH:MM–HH:MM  <app|Hidden|Away|Manual>  <title>` lines, one per event
/// overlapping the day, oldest first. Hidden and away rows never show a title.
pub fn render_day(
    store: &Store,
    date: Option<NaiveDate>,
    tz_offset_minutes: i32,
    clock: &dyn Clock,
) -> Result<String, EventError> {
    let offset = tz_offset_minutes
        .checked_mul(60)
        .and_then(FixedOffset::east_opt)
        .ok_or(EventError::Validation("time zone offset out of range"))?;
    let now = clock.now_ms();
    let date = date.unwrap_or_else(|| {
        DateTime::from_timestamp_millis(now)
            .unwrap_or(DateTime::UNIX_EPOCH)
            .with_timezone(&offset)
            .date_naive()
    });
    let day = DayRange::in_zone(date, &offset);
    let mut stmt = store.conn().prepare(
        "SELECT started_at, ended_at, hidden, afk, source, app_id, title FROM events
         WHERE started_at < ?2 AND coalesce(ended_at, ?3) > ?1
         ORDER BY started_at, id",
    )?;
    let rows = stmt.query_map(
        params![day.start_ms, day.end_ms, now.max(day.start_ms)],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        },
    )?;
    let mut out = String::new();
    for row in rows {
        out.push_str(&timeline_line(row?, &day, now, offset));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::FakeClock;
    use chrono::{NaiveDate, Utc};

    fn log_at(ms: Millis) -> (Store, EventLog, FakeClock) {
        let clock = FakeClock::new(ms);
        let store = Store::open_in_memory().unwrap();
        (store, EventLog::new(Arc::new(clock.clone())), clock)
    }

    fn focus(class: &str, title: &str, id: u64, ts: Millis) -> ShellFocus {
        ShellFocus {
            wm_class: Some(class.into()),
            title: Some(title.into()),
            window_id: Some(id),
            hidden: false,
            hidden_reason: None,
            ts_ms: ts,
        }
    }

    fn count(store: &Store, sql: &str) -> i64 {
        store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn assert_privacy(store: &Store) {
        assert_eq!(
            count(
                store,
                "SELECT count(*) FROM events WHERE hidden = 1 AND (title IS NOT NULL OR url IS NOT NULL)"
            ),
            0
        );
    }

    #[test]
    fn happy_path_closes_previous_and_opens_new() {
        let (store, mut log, _) = log_at(0);
        let a = log
            .on_shell_focus(&store, &focus("code", "main.rs", 1, 1000))
            .unwrap();
        let b = log
            .on_shell_focus(&store, &focus("firefox", "docs", 2, 5000))
            .unwrap();
        let FocusOutcome::Opened {
            event_id: a_id,
            closed: None,
        } = a
        else {
            panic!("{a:?}")
        };
        let FocusOutcome::Opened {
            closed: Some(c), ..
        } = b
        else {
            panic!("{b:?}")
        };
        assert_eq!(c, a_id);
        let ended: i64 = store
            .conn()
            .query_row("SELECT ended_at FROM events WHERE id = ?1", [a_id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(ended, 5000);
        assert_eq!(
            count(&store, "SELECT count(*) FROM events WHERE ended_at IS NULL"),
            1
        );
    }

    #[test]
    fn same_window_and_title_extends_without_new_row() {
        let (store, mut log, _) = log_at(0);
        log.on_shell_focus(&store, &focus("code", "main.rs", 1, 1000))
            .unwrap();
        let o = log
            .on_shell_focus(&store, &focus("code", "main.rs", 1, 2000))
            .unwrap();
        assert!(matches!(o, FocusOutcome::Extended { .. }));
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 1);
        // A title change in the same window is a new event.
        let o = log
            .on_shell_focus(&store, &focus("code", "lib.rs", 1, 3000))
            .unwrap();
        assert!(matches!(o, FocusOutcome::Opened { .. }));
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 2);
    }

    #[test]
    fn hidden_focus_stores_null_title_and_caller_reason() {
        let (store, mut log, _) = log_at(0);
        let mut f = focus("keepassxc", "Vault secrets", 3, 1000);
        f.hidden = true;
        f.hidden_reason = Some(HiddenReason::HelperOffline);
        log.on_shell_focus(&store, &f).unwrap();
        let (hidden, reason, title, app): (i64, String, Option<String>, Option<String>) = store
            .conn()
            .query_row(
                "SELECT hidden, hidden_reason, title, app_id FROM events",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (hidden, reason.as_str(), title, app),
            (1, "helper_offline", None, None)
        );
        assert_privacy(&store);
    }

    #[test]
    fn hidden_without_reason_defaults_to_hidden_app() {
        let (store, mut log, _) = log_at(0);
        let mut f = focus("x", "t", 1, 10);
        f.hidden = true;
        log.on_shell_focus(&store, &f).unwrap();
        assert_eq!(
            count(
                &store,
                "SELECT count(*) FROM events WHERE hidden_reason = 'hidden_app'"
            ),
            1
        );
    }

    #[test]
    fn own_app_is_forced_hidden_self_regardless_of_input() {
        let (store, mut log, _) = log_at(0);
        let mut f = focus(OWN_APP_ID, "Report Studio", 4, 10);
        f.hidden_reason = Some(HiddenReason::HiddenApp);
        log.on_shell_focus(&store, &f).unwrap();
        let (hidden, reason, title): (i64, String, Option<String>) = store
            .conn()
            .query_row("SELECT hidden, hidden_reason, title FROM events", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!((hidden, reason.as_str(), title), (1, "self", None));
        assert_privacy(&store);
    }

    #[test]
    fn missing_class_with_window_becomes_unknown() {
        let (store, mut log, _) = log_at(0);
        for (i, class) in [None, Some(String::new()), Some("  ".to_string())]
            .into_iter()
            .enumerate()
        {
            let mut f = focus("x", "t", 9, 100 * (i as i64 + 1));
            f.wm_class = class;
            log.on_shell_focus(&store, &f).unwrap();
        }
        // Same window, same title, same unknown app: one extended row.
        assert_eq!(
            count(
                &store,
                "SELECT count(*) FROM events WHERE app_id = 'unknown'"
            ),
            1
        );
    }

    #[test]
    fn no_focus_closes_open_event_and_opens_nothing() {
        let (store, mut log, _) = log_at(0);
        log.on_shell_focus(&store, &focus("code", "a", 1, 1000))
            .unwrap();
        let none = ShellFocus {
            wm_class: None,
            title: None,
            window_id: None,
            hidden: false,
            hidden_reason: None,
            ts_ms: 4000,
        };
        let o = log.on_shell_focus(&store, &none).unwrap();
        assert!(matches!(o, FocusOutcome::NoFocus { closed: Some(_) }));
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 1);
        assert_eq!(count(&store, "SELECT ended_at FROM events"), 4000);
        // Nothing open: closed is None.
        assert_eq!(
            log.on_shell_focus(&store, &none).unwrap(),
            FocusOutcome::NoFocus { closed: None }
        );
    }

    #[test]
    fn empty_title_is_stored_as_null_but_not_hidden() {
        let (store, mut log, _) = log_at(0);
        log.on_shell_focus(&store, &focus("code", "", 1, 10))
            .unwrap();
        let (title, hidden): (Option<String>, i64) = store
            .conn()
            .query_row("SELECT title, hidden FROM events", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((title, hidden), (None, 0));
    }

    #[test]
    fn long_title_is_truncated_to_1kb_on_a_char_boundary() {
        let (store, mut log, _) = log_at(0);
        // 4 KB+ of 3-byte chars: 1024 is not a multiple of 3.
        let title = "€".repeat(2000);
        log.on_shell_focus(&store, &focus("code", &title, 1, 10))
            .unwrap();
        let stored: String = store
            .conn()
            .query_row("SELECT title FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored.len(), 1023);
        assert!(title.starts_with(&stored));
    }

    #[test]
    fn truncate_utf8_leaves_short_strings_alone() {
        assert_eq!(truncate_utf8("héllo", 1024), "héllo");
        assert_eq!(truncate_utf8("héllo", 2), "h");
    }

    #[test]
    fn invalid_utf8_title_is_decoded_lossily_and_flagged() {
        let (s, lossy) = ShellFocus::title_from_bytes(b"ab\xffcd");
        assert!(lossy);
        assert_eq!(s, "ab\u{fffd}cd");
        let (s, lossy) = ShellFocus::title_from_bytes("ok".as_bytes());
        assert!(!lossy);
        assert_eq!(s, "ok");
    }

    #[test]
    fn stale_signal_closes_and_opens_at_the_same_clamped_instant() {
        let (store, mut log, clock) = log_at(9000);
        log.on_shell_focus(&store, &focus("code", "a", 1, 8000))
            .unwrap();
        clock.set_ms(9500);
        // Signal timestamped before the open event started.
        log.on_shell_focus(&store, &focus("firefox", "b", 2, 7000))
            .unwrap();
        assert_eq!(
            count(&store, "SELECT ended_at FROM events WHERE app_id = 'code'"),
            9500
        );
        assert_eq!(
            count(
                &store,
                "SELECT started_at FROM events WHERE app_id = 'firefox'"
            ),
            9500
        );
        // Receipt time itself earlier than the open row's start: clamp to that start.
        clock.set_ms(100);
        log.on_shell_focus(&store, &focus("vim", "c", 3, 50))
            .unwrap();
        assert_eq!(
            count(
                &store,
                "SELECT ended_at FROM events WHERE app_id = 'firefox'"
            ),
            9500
        );
        assert_eq!(
            count(&store, "SELECT started_at FROM events WHERE app_id = 'vim'"),
            9500
        );
        assert_eq!(
            count(
                &store,
                "SELECT count(*) FROM events a JOIN events b ON b.id = a.id + 1 WHERE b.started_at < a.ended_at"
            ),
            0
        );
    }

    #[test]
    fn same_class_and_title_with_different_window_id_is_a_new_row() {
        let (store, mut log, _) = log_at(0);
        log.on_shell_focus(&store, &focus("code", "main.rs", 1, 10))
            .unwrap();
        let o = log
            .on_shell_focus(&store, &focus("code", "main.rs", 2, 20))
            .unwrap();
        assert!(matches!(
            o,
            FocusOutcome::Opened {
                closed: Some(_),
                ..
            }
        ));
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 2);
    }

    #[test]
    fn hidden_rows_extend_only_with_the_same_reason() {
        let (store, mut log, _) = log_at(0);
        let mut h = focus("x", "t", 1, 10);
        h.hidden = true;
        h.hidden_reason = Some(HiddenReason::HiddenApp);
        log.on_shell_focus(&store, &h).unwrap();
        h.ts_ms = 20;
        assert!(matches!(
            log.on_shell_focus(&store, &h).unwrap(),
            FocusOutcome::Extended { .. }
        ));
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 1);
        h.ts_ms = 30;
        h.hidden_reason = Some(HiddenReason::NotApproved);
        assert!(matches!(
            log.on_shell_focus(&store, &h).unwrap(),
            FocusOutcome::Opened { .. }
        ));
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 2);
        assert_privacy(&store);
    }

    #[test]
    fn extended_row_stays_open() {
        let (store, mut log, _) = log_at(0);
        log.on_shell_focus(&store, &focus("code", "a", 1, 10))
            .unwrap();
        log.on_shell_focus(&store, &focus("code", "a", 1, 20))
            .unwrap();
        assert_eq!(
            count(&store, "SELECT count(*) FROM events WHERE ended_at IS NULL"),
            1
        );
    }

    #[test]
    fn all_null_hidden_shape_stores_a_clean_hidden_row() {
        let (store, mut log, _) = log_at(0);
        let f = ShellFocus {
            wm_class: None,
            title: None,
            window_id: None,
            hidden: true,
            hidden_reason: None,
            ts_ms: 10,
        };
        assert!(matches!(
            log.on_shell_focus(&store, &f).unwrap(),
            FocusOutcome::Opened { .. }
        ));
        assert_eq!(
            count(
                &store,
                "SELECT count(*) FROM events WHERE hidden = 1 AND title IS NULL AND url IS NULL AND app_id IS NULL"
            ),
            1
        );
    }

    #[test]
    fn emoji_straddling_the_1kb_boundary_is_cut_before_it() {
        let (store, mut log, _) = log_at(0);
        let title = format!("a{}", "\u{1F600}".repeat(600));
        log.on_shell_focus(&store, &focus("code", &title, 1, 10))
            .unwrap();
        let stored: String = store
            .conn()
            .query_row("SELECT title FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored.len(), 1 + 4 * 255);
        assert!(title.starts_with(&stored));
    }

    #[test]
    fn fresh_log_over_a_store_with_an_open_row_closes_it() {
        let (store, mut first, clock) = log_at(0);
        first
            .on_shell_focus(&store, &focus("code", "a", 1, 10))
            .unwrap();
        let mut fresh = EventLog::new(Arc::new(clock.clone()));
        let o = fresh
            .on_shell_focus(&store, &focus("code", "a", 1, 50))
            .unwrap();
        assert!(matches!(
            o,
            FocusOutcome::Opened {
                closed: Some(_),
                ..
            }
        ));
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 2);
        assert_eq!(
            count(&store, "SELECT count(*) FROM events WHERE ended_at IS NULL"),
            1
        );
        assert_eq!(
            count(&store, "SELECT ended_at FROM events ORDER BY id LIMIT 1"),
            50
        );
    }

    #[test]
    fn manual_task_past_day_end_keeps_duration_and_ends_at_day_end() {
        let (store, mut log, _) = log_at(0);
        let d = day();
        let at = d.end_ms - 10 * 60_000;
        let id = log.add_manual_task(&store, "Late", 60, &d, at).unwrap();
        let (s, e): (i64, i64) = store
            .conn()
            .query_row(
                "SELECT started_at, ended_at FROM events WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((s, e), (d.end_ms - 60 * 60_000, d.end_ms));
    }

    #[test]
    fn close_open_closes_everything_never_before_start() {
        let (store, mut log, _) = log_at(0);
        log.on_shell_focus(&store, &focus("code", "a", 1, 5000))
            .unwrap();
        assert_eq!(log.close_open(&store, 3000).unwrap(), 1);
        assert_eq!(count(&store, "SELECT ended_at FROM events"), 5000);
        assert_eq!(log.close_open(&store, 9000).unwrap(), 0);
    }

    fn day() -> DayRange {
        DayRange::in_zone(NaiveDate::from_ymd_opt(2026, 10, 22).unwrap(), &Utc)
    }

    #[test]
    fn manual_task_is_placed_at_at_for_minutes() {
        let (store, mut log, _) = log_at(0);
        let d = day();
        let at = d.start_ms + 9 * 3_600_000;
        let id = log
            .add_manual_task(&store, "  Standup  ", 30, &d, at)
            .unwrap();
        let (src, title, s, e, hidden): (String, String, i64, i64, i64) = store
            .conn()
            .query_row(
                "SELECT source, title, started_at, ended_at, hidden FROM events WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            (src.as_str(), title.as_str(), hidden),
            ("manual", "Standup", 0)
        );
        assert_eq!((s, e), (at, at + 30 * 60_000));
    }

    #[test]
    fn manual_task_outside_day_snaps_to_day_start() {
        let (store, mut log, _) = log_at(0);
        let d = day();
        let id = log
            .add_manual_task(&store, "Late", 1440, &d, d.end_ms + 5)
            .unwrap();
        let s: i64 = store
            .conn()
            .query_row("SELECT started_at FROM events WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(s, d.start_ms);
    }

    #[test]
    fn manual_task_validation_uses_design_copy() {
        let (store, mut log, _) = log_at(0);
        let d = day();
        for (t, m, msg) in [
            ("", 10, "Give the task a name"),
            ("   ", 10, "Give the task a name"),
            ("x", 0, "1 to 1,440 minutes"),
            ("x", 1441, "1 to 1,440 minutes"),
        ] {
            match log.add_manual_task(&store, t, m, &d, d.start_ms) {
                Err(EventError::Validation(got)) => assert_eq!(got, msg),
                other => panic!("{other:?}"),
            }
        }
        assert!(log.add_manual_task(&store, "x", 1, &d, d.start_ms).is_ok());
        assert!(
            log.add_manual_task(&store, "x", 1440, &d, d.start_ms)
                .is_ok()
        );
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 2);
    }

    #[test]
    fn privacy_invariant_holds_across_a_mixed_day() {
        let (store, mut log, _) = log_at(0);
        log.on_shell_focus(&store, &focus("code", "secret.rs", 1, 10))
            .unwrap();
        let mut h = focus("bank", "Account 1234", 2, 20);
        h.hidden = true;
        log.on_shell_focus(&store, &h).unwrap();
        log.on_shell_focus(&store, &focus(OWN_APP_ID, "WorkLens", 3, 30))
            .unwrap();
        log.add_manual_task(&store, "Call", 15, &day(), day().start_ms)
            .unwrap();
        assert_privacy(&store);
        assert_eq!(
            count(&store, "SELECT count(*) FROM events WHERE hidden = 1"),
            2
        );
    }
}

#[cfg(test)]
mod afk_tests {
    use super::*;
    use crate::time::FakeClock;

    fn setup() -> (Store, EventLog, FakeClock) {
        let clock = FakeClock::new(0);
        let store = Store::open_in_memory().unwrap();
        (store, EventLog::new(Arc::new(clock.clone())), clock)
    }

    fn focus(class: &str, id: u64, ts: Millis) -> ShellFocus {
        ShellFocus {
            wm_class: Some(class.into()),
            title: Some("t".into()),
            window_id: Some(id),
            hidden: false,
            hidden_reason: None,
            ts_ms: ts,
        }
    }

    fn n(store: &Store, sql: &str) -> i64 {
        store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn locked_closes_work_row_and_opens_an_afk_gap() {
        let (store, mut log, _) = setup();
        log.on_shell_focus(&store, &focus("code", 1, 1000)).unwrap();
        let out = log.on_session(&store, SessionSignal::Locked, 5000).unwrap();
        assert!(matches!(
            out,
            SessionOutcome::GapOpened {
                closed: Some(_),
                ..
            }
        ));
        assert_eq!(n(&store, "SELECT ended_at FROM events WHERE afk = 0"), 5000);
        let row: (String, i64, i64, Option<i64>) = store
            .conn()
            .query_row(
                "SELECT source, hidden, started_at, ended_at FROM events WHERE afk = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (row.0.as_str(), row.1, row.2, row.3),
            ("shell", 0, 5000, None)
        );
        assert_eq!(
            n(
                &store,
                "SELECT count(*) FROM events WHERE afk = 1 AND app_id IS NULL AND title IS NULL AND url IS NULL"
            ),
            1
        );
    }

    #[test]
    fn unlocked_closes_the_gap_and_reopens_nothing() {
        let (store, mut log, _) = setup();
        log.on_shell_focus(&store, &focus("code", 1, 1000)).unwrap();
        log.on_session(&store, SessionSignal::Locked, 5000).unwrap();
        let out = log
            .on_session(&store, SessionSignal::Unlocked, 9000)
            .unwrap();
        assert!(matches!(out, SessionOutcome::GapClosed { .. }));
        assert_eq!(n(&store, "SELECT ended_at FROM events WHERE afk = 1"), 9000);
        assert_eq!(n(&store, "SELECT count(*) FROM events"), 2);
        assert_eq!(
            n(&store, "SELECT count(*) FROM events WHERE ended_at IS NULL"),
            0
        );
        // The next focus reopens work time.
        log.on_shell_focus(&store, &focus("code", 1, 9500)).unwrap();
        assert_eq!(
            n(
                &store,
                "SELECT started_at FROM events WHERE ended_at IS NULL"
            ),
            9500
        );
    }

    #[test]
    fn repeated_lock_signals_are_idempotent() {
        let (store, mut log, _) = setup();
        log.on_shell_focus(&store, &focus("code", 1, 1000)).unwrap();
        log.on_session(&store, SessionSignal::Locked, 5000).unwrap();
        for s in [
            SessionSignal::Locked,
            SessionSignal::Sleep,
            SessionSignal::Idle,
        ] {
            assert_eq!(
                log.on_session(&store, s, 6000).unwrap(),
                SessionOutcome::Unchanged
            );
        }
        assert_eq!(n(&store, "SELECT count(*) FROM events WHERE afk = 1"), 1);
        assert_eq!(
            n(&store, "SELECT started_at FROM events WHERE afk = 1"),
            5000
        );
    }

    #[test]
    fn sleep_without_locked_behaves_like_locked_and_wake_ends_it() {
        let (store, mut log, _) = setup();
        log.on_shell_focus(&store, &focus("code", 1, 1000)).unwrap();
        log.on_session(&store, SessionSignal::Sleep, 4000).unwrap();
        assert_eq!(n(&store, "SELECT ended_at FROM events WHERE afk = 0"), 4000);
        assert_eq!(
            n(
                &store,
                "SELECT count(*) FROM events WHERE afk = 1 AND ended_at IS NULL"
            ),
            1
        );
        log.on_session(&store, SessionSignal::Wake, 90_000).unwrap();
        assert_eq!(
            n(&store, "SELECT ended_at FROM events WHERE afk = 1"),
            90_000
        );
    }

    #[test]
    fn idle_then_active_makes_a_gap() {
        let (store, mut log, _) = setup();
        log.on_shell_focus(&store, &focus("code", 1, 1000)).unwrap();
        log.on_session(&store, SessionSignal::Idle, 301_000)
            .unwrap();
        log.on_session(&store, SessionSignal::Active, 400_000)
            .unwrap();
        assert_eq!(
            n(
                &store,
                "SELECT ended_at - started_at FROM events WHERE afk = 1"
            ),
            99_000
        );
    }

    #[test]
    fn resume_signal_without_a_gap_is_a_no_op() {
        let (store, mut log, _) = setup();
        for s in [
            SessionSignal::Unlocked,
            SessionSignal::Active,
            SessionSignal::Wake,
        ] {
            assert_eq!(
                log.on_session(&store, s, 10).unwrap(),
                SessionOutcome::Unchanged
            );
        }
        assert_eq!(n(&store, "SELECT count(*) FROM events"), 0);
    }

    #[test]
    fn lock_with_nothing_open_still_opens_a_gap() {
        let (store, mut log, _) = setup();
        let out = log.on_session(&store, SessionSignal::Locked, 100).unwrap();
        assert!(matches!(
            out,
            SessionOutcome::GapOpened { closed: None, .. }
        ));
    }

    #[test]
    fn focus_during_a_gap_is_ignored_and_after_resume_opens() {
        let (store, mut log, _) = setup();
        log.on_session(&store, SessionSignal::Locked, 100).unwrap();
        let out = log.on_shell_focus(&store, &focus("gdm", 7, 200)).unwrap();
        assert_eq!(out, FocusOutcome::Ignored);
        assert_eq!(n(&store, "SELECT count(*) FROM events WHERE afk = 0"), 0);
        log.on_session(&store, SessionSignal::Unlocked, 300)
            .unwrap();
        let out = log.on_shell_focus(&store, &focus("code", 1, 400)).unwrap();
        assert!(matches!(out, FocusOutcome::Opened { closed: None, .. }));
    }

    #[test]
    fn no_work_interval_overlaps_the_locked_span() {
        let (store, mut log, _) = setup();
        log.on_shell_focus(&store, &focus("code", 1, 1000)).unwrap();
        log.on_session(&store, SessionSignal::Locked, 5000).unwrap();
        log.on_shell_focus(&store, &focus("lockscreen", 2, 6000))
            .unwrap();
        log.on_session(&store, SessionSignal::Unlocked, 9000)
            .unwrap();
        log.on_shell_focus(&store, &focus("code", 1, 9000)).unwrap();
        assert_eq!(
            n(
                &store,
                "SELECT count(*) FROM events
                 WHERE afk = 0 AND started_at < 9000 AND coalesce(ended_at, 9223372036854775807) > 5000"
            ),
            0
        );
    }

    #[test]
    fn stale_lock_signal_is_clamped_to_the_open_rows_start() {
        let (store, mut log, clock) = setup();
        log.on_shell_focus(&store, &focus("code", 1, 8000)).unwrap();
        clock.set_ms(9500);
        log.on_session(&store, SessionSignal::Locked, 7000).unwrap();
        assert_eq!(n(&store, "SELECT ended_at FROM events WHERE afk = 0"), 9500);
        assert_eq!(
            n(&store, "SELECT started_at FROM events WHERE afk = 1"),
            9500
        );
    }

    #[test]
    fn gap_rows_satisfy_the_privacy_invariant() {
        let (store, mut log, _) = setup();
        log.on_session(&store, SessionSignal::Locked, 1).unwrap();
        assert_eq!(
            n(
                &store,
                "SELECT count(*) FROM events WHERE hidden = 1 AND (title IS NOT NULL OR url IS NOT NULL)"
            ),
            0
        );
    }
}
