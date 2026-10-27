//! Browser-extension events (spec F2): ingest into `events` rows.
//!
//! The extension (via the native host) reports which tab of an approved work
//! profile is focused. Approved focus events are stored as `source = 'browser'`
//! rows; unapproved tokens are never stored. Whether an event may reach the
//! [`Gate`](super::gate::Gate) is decided here, at ingest (ruling R2): stale
//! events (older than [`STALE_MS`] relative to the clock) are stored but never
//! handed to the gate.

use rusqlite::{OptionalExtension, params};

use super::{EventError, EventLog, MAX_TITLE_BYTES, truncate_utf8};
use crate::store::Store;
use crate::time::Millis;

/// Events older than this (clock − ts) are stored but never used by the gate.
pub const STALE_MS: Millis = 10 * 60_000;
/// Stored URLs are cut to this many bytes (on a char boundary).
pub const MAX_URL_BYTES: usize = 2048;
/// Events dated more than this after the clock's now are "future-dated":
/// stored as point rows, never used for row bounds or by the gate.
pub const MAX_FUTURE_MS: Millis = 100;

/// What the extension saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserKind {
    /// A window of the profile gained focus (or its active tab changed).
    Focus,
    /// Focus left every window of the profile (`WINDOW_ID_NONE`).
    Blur,
}

/// One event from the browser extension, already parsed by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserEvent {
    pub profile: String,
    /// The browser the profile is bound to (rulings S2, S9): `pairing::admit`
    /// passes an approved event on only when the host's `hostHello.browser`
    /// is of the bound browser's family, and sets this to the bound
    /// browser. The gate lets the event authorise only a window of the same
    /// [`BrowserFamily`](crate::rules::browser_title::BrowserFamily).
    /// Required for an approved event (`EventLog::on_browser` rejects
    /// `None`); `None` authorises nothing.
    pub browser: Option<String>,
    /// The caller checked the event's token against the approved allow-list.
    pub token_ok: bool,
    pub kind: BrowserKind,
    pub url: Option<String>,
    pub title: Option<String>,
    pub ts_ms: Millis,
}

impl BrowserEvent {
    /// Older than [`STALE_MS`] at `now_ms`.
    pub fn is_stale(&self, now_ms: Millis) -> bool {
        now_ms.saturating_sub(self.ts_ms) > STALE_MS
    }

    /// Dated more than [`MAX_FUTURE_MS`] after `now_ms`.
    pub fn is_future(&self, now_ms: Millis) -> bool {
        self.ts_ms > now_ms.saturating_add(MAX_FUTURE_MS)
    }
}

/// What an [`EventLog::on_browser`] call did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserOutcome {
    /// An approved focus event was written. `for_gate` is false when stale or
    /// future-dated.
    Stored { event_id: i64, for_gate: bool },
    /// The same (profile, title, url, ts) is already stored: nothing written.
    Duplicate { event_id: i64 },
    /// An approved blur: not stored; it ends the profile's open browser row.
    Blur { closed: Option<i64>, for_gate: bool },
    /// Unknown token: nothing stored; the UI lists the profile as asking to pair.
    PairingRequest { profile: String },
    /// An approved profile's message reported from another (or an unknown)
    /// browser family than the one it paired from: dropped, nothing stored
    /// or gated (`Session::on_extension`; for S6 diagnostics).
    WrongBrowser { profile: String },
}

impl BrowserOutcome {
    /// True when the caller should hand the event to `Gate::on_browser_event`.
    pub fn for_gate(&self) -> bool {
        match self {
            Self::Stored { for_gate, .. } | Self::Blur { for_gate, .. } => *for_gate,
            Self::Duplicate { .. } | Self::PairingRequest { .. } | Self::WrongBrowser { .. } => {
                false
            }
        }
    }
}

/// Strip the query string, the fragment and any userinfo (`user:pass@`, R16),
/// then cut to [`MAX_URL_BYTES`]; empty → `None`. Userinfo is looked for only
/// in the authority (between `://` and the first `/`, `?` or `#`), so an `@`
/// in the path is kept.
pub fn clean_url(url: Option<&str>) -> Option<String> {
    let url = url?;
    let base = url.split(['?', '#']).next().unwrap_or_default().trim();
    let base = strip_userinfo(base);
    let base = truncate_utf8(&base, MAX_URL_BYTES);
    (!base.is_empty()).then(|| base.to_owned())
}

/// Remove `userinfo@` from the authority of a URL without query or fragment.
fn strip_userinfo(url: &str) -> std::borrow::Cow<'_, str> {
    let Some(scheme_end) = url.find("://").map(|i| i + 3) else {
        return url.into();
    };
    let (head, rest) = url.split_at(scheme_end);
    let authority_end = rest.find('/').unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{head}{}", &rest[at + 1..]).into(),
        None => url.into(),
    }
}

/// Cut a title to [`MAX_TITLE_BYTES`]; empty → `None`.
fn clean_title(title: Option<&str>) -> Option<String> {
    title
        .map(|t| truncate_utf8(t, MAX_TITLE_BYTES))
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

impl EventLog {
    /// Ingest one browser-extension event (spec F2).
    ///
    /// * Unapproved token → [`BrowserOutcome::PairingRequest`]; nothing stored.
    /// * Approved focus → a `source = 'browser'` row from `ts_ms`, open until
    ///   the profile's next focus or blur; the profile's previous open row ends
    ///   at `ts_ms`. Re-delivery of the same (browser, profile, title, url,
    ///   ts) is [`BrowserOutcome::Duplicate`].
    /// * Approved blur → not stored; ends the profile's open row.
    /// * Approved event without a browser → [`EventError::Validation`];
    ///   nothing stored (`pairing::admit` always sets the bound browser).
    ///
    /// A profile is its (browser, name) pair (ruling S10): `events.browser`
    /// holds the event's (trimmed) browser, and every row bound below is per
    /// pair, so same-named profiles of two browsers never end each other's
    /// rows.
    ///
    /// Only an in-order event bounds rows. An event is out of order when it is
    /// future-dated (more than [`MAX_FUTURE_MS`] past the clock) or when one of
    /// the profile's span rows starts or ends after it (reordered or late
    /// delivery). An out-of-order focus is stored as a point row
    /// (`ended_at = started_at`) and an out-of-order blur closes nothing, so a
    /// skewed or late event can never leave a row open indefinitely. Point
    /// rows are ignored when ordering, so one future-dated event does not make
    /// later in-order events look late.
    ///
    /// Stale (older than [`STALE_MS`]) and future-dated events clear
    /// `for_gate`; both are still stored (ruling R2).
    pub fn on_browser(
        &mut self,
        store: &Store,
        ev: &BrowserEvent,
    ) -> Result<BrowserOutcome, EventError> {
        let profile = ev.profile.trim();
        if profile.is_empty() {
            return Err(EventError::Validation("browser event without a profile"));
        }
        if !ev.token_ok {
            return Ok(BrowserOutcome::PairingRequest {
                profile: profile.to_owned(),
            });
        }
        // Rows are keyed by (browser, profile) (ruling S10); an approved
        // event always names its bound browser.
        let Some(browser) = ev
            .browser
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
        else {
            return Err(EventError::Validation(
                "approved browser event without a browser",
            ));
        };
        let now = self.clock.now_ms();
        let future = ev.is_future(now);
        let for_gate = !ev.is_stale(now) && !future;
        // The latest edge (start, or end once closed) of the profile's span rows.
        let latest_edge: Option<Millis> = store.conn().query_row(
            "SELECT max(coalesce(ended_at, started_at)) FROM events
             WHERE source = 'browser' AND profile = ?1 AND browser IS ?2
               AND (ended_at IS NULL OR ended_at > started_at)",
            params![profile, browser],
            |r| r.get(0),
        )?;
        let in_order = !future && latest_edge.is_none_or(|edge| ev.ts_ms >= edge);
        let open: Option<(i64, Millis)> = store
            .conn()
            .query_row(
                "SELECT id, started_at FROM events
                 WHERE source = 'browser' AND profile = ?1 AND browser IS ?2
                   AND ended_at IS NULL
                 ORDER BY started_at DESC, id DESC LIMIT 1",
                params![profile, browser],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        // Only an in-order event may end the open row.
        let ends_open = open.filter(|_| in_order);

        match ev.kind {
            BrowserKind::Blur => {
                if let Some((id, _)) = ends_open {
                    store.conn().execute(
                        "UPDATE events SET ended_at = ?1 WHERE id = ?2",
                        params![ev.ts_ms, id],
                    )?;
                }
                Ok(BrowserOutcome::Blur {
                    closed: ends_open.map(|(id, _)| id),
                    for_gate,
                })
            }
            BrowserKind::Focus => {
                let url = clean_url(ev.url.as_deref());
                let title = clean_title(ev.title.as_deref());
                let dup: Option<i64> = store
                    .conn()
                    .query_row(
                        "SELECT id FROM events
                         WHERE source = 'browser' AND profile = ?1 AND browser IS ?2
                           AND title IS ?3 AND url IS ?4 AND started_at = ?5
                         ORDER BY id LIMIT 1",
                        params![profile, browser, title, url, ev.ts_ms],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(event_id) = dup {
                    return Ok(BrowserOutcome::Duplicate { event_id });
                }
                let tx = store.conn().unchecked_transaction()?;
                if let Some((id, _)) = ends_open {
                    tx.execute(
                        "UPDATE events SET ended_at = ?1 WHERE id = ?2",
                        params![ev.ts_ms, id],
                    )?;
                }
                // Out of order: a point row.
                let ended_at = (!in_order).then_some(ev.ts_ms);
                tx.execute(
                    "INSERT INTO events (source, profile, browser, url, title, started_at, ended_at, session_id)
                     VALUES ('browser', ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![profile, browser, url, title, ev.ts_ms, ended_at, self.session_id],
                )?;
                let event_id = tx.last_insert_rowid();
                tx.commit()?;
                Ok(BrowserOutcome::Stored { event_id, for_gate })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::time::FakeClock;

    const NOW: Millis = 1_800_000_000_000;

    fn setup() -> (Store, EventLog, FakeClock) {
        let clock = FakeClock::new(NOW);
        let store = Store::open_in_memory().unwrap();
        (store, EventLog::new(Arc::new(clock.clone())), clock)
    }

    fn ev(profile: &str, kind: BrowserKind, title: &str, url: &str, ts: Millis) -> BrowserEvent {
        BrowserEvent {
            profile: profile.into(),
            browser: Some("firefox".into()),
            token_ok: true,
            kind,
            url: Some(url.into()),
            title: Some(title.into()),
            ts_ms: ts,
        }
    }

    fn focus(profile: &str, title: &str, url: &str, ts: Millis) -> BrowserEvent {
        ev(profile, BrowserKind::Focus, title, url, ts)
    }

    fn blur(profile: &str, ts: Millis) -> BrowserEvent {
        BrowserEvent {
            profile: profile.into(),
            browser: Some("firefox".into()),
            token_ok: true,
            kind: BrowserKind::Blur,
            url: None,
            title: None,
            ts_ms: ts,
        }
    }

    fn count(store: &Store, sql: &str) -> i64 {
        store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    type Row = (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Millis,
        Option<Millis>,
        i64,
    );

    fn row(store: &Store, id: i64) -> Row {
        store
            .conn()
            .query_row(
                "SELECT source, profile, url, title, started_at, ended_at, hidden
                 FROM events WHERE id = ?1",
                [id],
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
            )
            .unwrap()
    }

    fn stored_id(o: &BrowserOutcome) -> i64 {
        match o {
            BrowserOutcome::Stored { event_id, .. } => *event_id,
            other => panic!("expected Stored, got {other:?}"),
        }
    }

    #[test]
    fn approved_focus_is_stored_with_a_cleaned_url() {
        let (store, mut log, _) = setup();
        let o = log
            .on_browser(
                &store,
                &focus(
                    "Work",
                    "Gmail",
                    "https://mail.google.com/mail/u/0/?tab=rm&ogbl#inbox/abc",
                    NOW - 50,
                ),
            )
            .unwrap();
        assert!(o.for_gate(), "{o:?}");
        let r = row(&store, stored_id(&o));
        assert_eq!(
            r,
            (
                "browser".to_owned(),
                Some("Work".to_owned()),
                Some("https://mail.google.com/mail/u/0/".to_owned()),
                Some("Gmail".to_owned()),
                NOW - 50,
                None,
                0
            )
        );
    }

    #[test]
    fn clean_url_strips_query_and_fragment_and_empties_to_null() {
        assert_eq!(
            clean_url(Some("https://a.example/p?q=1#f")).as_deref(),
            Some("https://a.example/p")
        );
        assert_eq!(
            clean_url(Some("https://a.example/p#f?x")).as_deref(),
            Some("https://a.example/p")
        );
        assert_eq!(clean_url(Some("")), None);
        assert_eq!(clean_url(Some("?only=query")), None);
        assert_eq!(clean_url(None), None);
    }

    #[test]
    fn clean_url_strips_userinfo_from_the_authority_only() {
        let cases = [
            ("https://user:pass@example.test/p", "https://example.test/p"),
            (
                "https://user@example.test:8443/p",
                "https://example.test:8443/p",
            ),
            ("https://a:b@example.test", "https://example.test"),
            // An @ in the path is not userinfo.
            (
                "https://example.test/@alice/repo",
                "https://example.test/@alice/repo",
            ),
            (
                "https://u:p@example.test/@alice",
                "https://example.test/@alice",
            ),
            // An @ after the stripped query or fragment never matters.
            (
                "https://example.test/p?to=a@b.test",
                "https://example.test/p",
            ),
            ("https://example.test?x=a@b", "https://example.test"),
            ("https://example.test#me@x", "https://example.test"),
        ];
        for (raw, want) in cases {
            assert_eq!(clean_url(Some(raw)).as_deref(), Some(want), "{raw}");
        }
    }

    #[test]
    fn stored_url_never_carries_credentials() {
        let (store, mut log, _) = setup();
        let o = log
            .on_browser(
                &store,
                &focus(
                    "Work",
                    "Admin",
                    "https://admin:hunter2@intranet.test/x?y",
                    NOW,
                ),
            )
            .unwrap();
        let (_, _, url, ..) = row(&store, stored_id(&o));
        assert_eq!(url.as_deref(), Some("https://intranet.test/x"));
        let n: i64 = store
            .conn()
            .query_row(
                "SELECT count(*) FROM events WHERE url LIKE '%hunter2%' OR url LIKE '%admin%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn long_url_and_title_are_cut_on_char_boundaries() {
        let (store, mut log, _) = setup();
        // 2047 ASCII bytes then a 4-byte char straddling the 2 KB limit.
        let url = format!("https://{}\u{1F600}tail", "a".repeat(2047 - 8));
        let title = format!("{}\u{1F600}", "t".repeat(1022));
        let o = log
            .on_browser(&store, &focus("Work", &title, &url, NOW))
            .unwrap();
        let (_, _, url, title, ..) = row(&store, stored_id(&o));
        let (url, title) = (url.unwrap(), title.unwrap());
        assert_eq!(url.len(), 2047);
        assert!(url.ends_with('a'));
        assert_eq!(title.len(), 1022);
    }

    #[test]
    fn new_tab_with_empty_url_is_stored_with_null_url() {
        let (store, mut log, _) = setup();
        let o = log
            .on_browser(&store, &focus("Work", "New Tab", "", NOW))
            .unwrap();
        let (_, _, url, title, ..) = row(&store, stored_id(&o));
        assert_eq!((url, title.as_deref()), (None, Some("New Tab")));
    }

    #[test]
    fn duplicate_event_is_idempotent() {
        let (store, mut log, _) = setup();
        let e = focus("Work", "Gmail", "https://mail.google.com/?a=1", NOW);
        let id = stored_id(&log.on_browser(&store, &e).unwrap());
        // A replay differing only in the stripped query is the same event.
        let mut replay = e.clone();
        replay.url = Some("https://mail.google.com/?a=2".into());
        for again in [e.clone(), replay] {
            let o = log.on_browser(&store, &again).unwrap();
            assert_eq!(o, BrowserOutcome::Duplicate { event_id: id });
            assert!(!o.for_gate());
        }
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 1);
        // A different timestamp is a new event.
        let mut later = e;
        later.ts_ms += 1;
        assert!(matches!(
            log.on_browser(&store, &later).unwrap(),
            BrowserOutcome::Stored { .. }
        ));
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 2);
    }

    #[test]
    fn unapproved_token_is_never_stored() {
        let (store, mut log, _) = setup();
        for kind in [BrowserKind::Focus, BrowserKind::Blur] {
            let mut e = ev("Personal", kind, "Bank", "https://bank.example/", NOW);
            e.token_ok = false;
            let o = log.on_browser(&store, &e).unwrap();
            assert_eq!(
                o,
                BrowserOutcome::PairingRequest {
                    profile: "Personal".into()
                }
            );
            assert!(!o.for_gate());
        }
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 0);
    }

    #[test]
    fn stale_event_is_stored_but_not_for_the_gate() {
        let (store, mut log, _) = setup();
        let stale = log
            .on_browser(&store, &focus("Work", "Old", "", NOW - 11 * 60_000))
            .unwrap();
        assert!(matches!(
            stale,
            BrowserOutcome::Stored {
                for_gate: false,
                ..
            }
        ));
        // Exactly ten minutes old is still fresh.
        let edge = log
            .on_browser(&store, &focus("Work", "Edge", "", NOW - STALE_MS))
            .unwrap();
        assert!(edge.for_gate(), "{edge:?}");
        let stale_blur = log
            .on_browser(&store, &blur("Work", NOW - 11 * 60_000))
            .unwrap();
        assert!(!stale_blur.for_gate());
        assert_eq!(
            count(
                &store,
                "SELECT count(*) FROM events WHERE source = 'browser'"
            ),
            2
        );
    }

    #[test]
    fn focus_and_blur_bound_the_profiles_open_row() {
        let (store, mut log, clock) = setup();
        // Every event below has already happened (none is future-dated).
        clock.set_ms(NOW + 5_000);
        let a = stored_id(
            &log.on_browser(&store, &focus("Work", "A", "", NOW))
                .unwrap(),
        );
        let p = stored_id(
            &log.on_browser(&store, &focus("Other", "P", "", NOW + 10))
                .unwrap(),
        );
        // The next focus from Work ends Work's row only.
        let b = stored_id(
            &log.on_browser(&store, &focus("Work", "B", "", NOW + 1_000))
                .unwrap(),
        );
        assert_eq!(row(&store, a).5, Some(NOW + 1_000));
        assert_eq!(row(&store, p).5, None);
        // A blur is not stored and ends Work's open row.
        let o = log.on_browser(&store, &blur("Work", NOW + 3_000)).unwrap();
        assert_eq!(
            o,
            BrowserOutcome::Blur {
                closed: Some(b),
                for_gate: true
            }
        );
        assert_eq!(row(&store, b).5, Some(NOW + 3_000));
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 3);
        // A blur with nothing open closes nothing.
        let o = log.on_browser(&store, &blur("Work", NOW + 4_000)).unwrap();
        assert_eq!(
            o,
            BrowserOutcome::Blur {
                closed: None,
                for_gate: true
            }
        );
    }

    #[test]
    fn out_of_order_focus_is_a_point_row_and_leaves_the_open_row_alone() {
        let (store, mut log, _) = setup();
        let open = stored_id(
            &log.on_browser(&store, &focus("Work", "New", "", NOW))
                .unwrap(),
        );
        let late = stored_id(
            &log.on_browser(&store, &focus("Work", "Older", "", NOW - 5_000))
                .unwrap(),
        );
        assert_eq!(row(&store, open).5, None);
        assert_eq!(row(&store, late).5, Some(NOW - 5_000));
        // A blur older than the open row does not end it before its start.
        log.on_browser(&store, &blur("Work", NOW - 1)).unwrap();
        assert_eq!(row(&store, open).5, None);
    }

    fn open_rows(store: &Store) -> i64 {
        count(
            store,
            "SELECT count(*) FROM events WHERE source = 'browser' AND ended_at IS NULL",
        )
    }

    #[test]
    fn future_dated_focus_is_a_point_row_that_never_reaches_the_gate() {
        let (store, mut log, clock) = setup();
        let a = stored_id(
            &log.on_browser(&store, &focus("Work", "A", "", NOW))
                .unwrap(),
        );
        // Dated 30 s ahead of the clock: stored as a point, not for the gate.
        let f = log
            .on_browser(&store, &focus("Work", "Future", "", NOW + 30_000))
            .unwrap();
        assert!(!f.for_gate(), "{f:?}");
        let fr = row(&store, stored_id(&f));
        assert_eq!((fr.4, fr.5), (NOW + 30_000, Some(NOW + 30_000)));
        assert_eq!(row(&store, a).5, None, "the open row is untouched");
        // Within the 100 ms tolerance is not future.
        let near = log
            .on_browser(&store, &focus("Work", "Near", "", NOW + 100))
            .unwrap();
        assert!(near.for_gate(), "{near:?}");
        assert_eq!(row(&store, a).5, Some(NOW + 100));
        let near_id = stored_id(&near);
        // The future point row does not make later normal events "late".
        clock.set_ms(NOW + 1_000);
        let b = stored_id(
            &log.on_browser(&store, &focus("Work", "B", "", NOW + 1_000))
                .unwrap(),
        );
        assert_eq!(row(&store, near_id).5, Some(NOW + 1_000));
        assert_eq!(row(&store, b).5, None);
        // A future blur closes nothing and is not for the gate.
        let fb = log.on_browser(&store, &blur("Work", NOW + 30_000)).unwrap();
        assert_eq!(
            fb,
            BrowserOutcome::Blur {
                closed: None,
                for_gate: false
            }
        );
        // A real blur still ends the open row.
        clock.set_ms(NOW + 2_000);
        log.on_browser(&store, &blur("Work", NOW + 2_000)).unwrap();
        assert_eq!(row(&store, b).5, Some(NOW + 2_000));
        assert_eq!(open_rows(&store), 0);
    }

    #[test]
    fn late_focus_after_a_blur_is_a_point_row_not_an_open_row() {
        let (store, mut log, clock) = setup();
        clock.set_ms(NOW + 2_000);
        let a = stored_id(
            &log.on_browser(&store, &focus("Work", "A", "", NOW))
                .unwrap(),
        );
        log.on_browser(&store, &blur("Work", NOW + 1_000)).unwrap();
        assert_eq!(row(&store, a).5, Some(NOW + 1_000));
        // Dated inside A's span, delivered after the blur.
        let late = stored_id(
            &log.on_browser(&store, &focus("Work", "Late", "", NOW + 500))
                .unwrap(),
        );
        let r = row(&store, late);
        assert_eq!((r.4, r.5), (NOW + 500, Some(NOW + 500)));
        assert_eq!(open_rows(&store), 0);
        // Other profiles are unaffected by Work's later rows.
        log.on_browser(&store, &focus("Other", "O", "", NOW + 500))
            .unwrap();
        assert_eq!(open_rows(&store), 1);
    }

    // ---- ruling S10: browser rows are keyed by (browser, profile) ----

    fn from(browser: Option<&str>, ev: BrowserEvent) -> BrowserEvent {
        BrowserEvent {
            browser: browser.map(Into::into),
            ..ev
        }
    }

    fn browser_of(store: &Store, id: i64) -> Option<String> {
        store
            .conn()
            .query_row("SELECT browser FROM events WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
    }

    #[test]
    fn stored_rows_carry_their_browser() {
        let (store, mut log, _) = setup();
        let ff = stored_id(
            &log.on_browser(&store, &focus("Work", "A", "", NOW))
                .unwrap(),
        );
        assert_eq!(browser_of(&store, ff).as_deref(), Some("firefox"));
    }

    #[test]
    fn an_approved_event_without_a_browser_is_rejected_and_not_stored() {
        let (store, mut log, _) = setup();
        for browser in [None, Some(""), Some("  ")] {
            for kind in [BrowserKind::Focus, BrowserKind::Blur] {
                let e = from(browser, ev("Work", kind, "A", "", NOW));
                assert!(
                    matches!(log.on_browser(&store, &e), Err(EventError::Validation(_))),
                    "{browser:?} {kind:?}"
                );
            }
        }
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 0);
        // A pending (unapproved) one is still just a pairing request.
        let mut e = from(None, focus("Work", "A", "", NOW));
        e.token_ok = false;
        assert!(matches!(
            log.on_browser(&store, &e).unwrap(),
            BrowserOutcome::PairingRequest { .. }
        ));
    }

    #[test]
    fn same_named_profiles_of_two_browsers_have_their_own_open_rows() {
        let (store, mut log, clock) = setup();
        clock.set_ms(NOW + 5_000);
        let chrome = |e| from(Some("google-chrome"), e);
        let c = stored_id(
            &log.on_browser(&store, &chrome(focus("Work", "Mail", "", NOW)))
                .unwrap(),
        );
        // Firefox's "Work" row opens without ending Chrome's.
        let f = stored_id(
            &log.on_browser(&store, &focus("Work", "Docs", "", NOW + 10))
                .unwrap(),
        );
        assert_eq!(row(&store, c).5, None);
        // Firefox's blur ends only Firefox's row.
        let o = log.on_browser(&store, &blur("Work", NOW + 1_000)).unwrap();
        assert_eq!(
            o,
            BrowserOutcome::Blur {
                closed: Some(f),
                for_gate: true
            }
        );
        assert_eq!(row(&store, c).5, None);
        // Chrome's later focus is in order for Chrome (Firefox's rows do not
        // count) and ends Chrome's row.
        let c2 = stored_id(
            &log.on_browser(&store, &chrome(focus("Work", "Mail 2", "", NOW + 500)))
                .unwrap(),
        );
        assert_eq!(row(&store, c).5, Some(NOW + 500));
        assert_eq!(row(&store, c2).5, None, "an open row, not a point row");
    }

    #[test]
    fn the_same_event_from_another_browser_is_not_a_duplicate() {
        let (store, mut log, _) = setup();
        let e = focus("Work", "Gmail", "https://mail.example/", NOW);
        log.on_browser(&store, &e).unwrap();
        let o = log
            .on_browser(&store, &from(Some("chromium"), e.clone()))
            .unwrap();
        assert!(matches!(o, BrowserOutcome::Stored { .. }), "{o:?}");
        assert!(matches!(
            log.on_browser(&store, &e).unwrap(),
            BrowserOutcome::Duplicate { .. }
        ));
    }

    #[test]
    fn missing_profile_is_rejected() {
        let (store, mut log, _) = setup();
        for p in ["", "   "] {
            let e = focus(p, "t", "", NOW);
            assert!(matches!(
                log.on_browser(&store, &e),
                Err(EventError::Validation(_))
            ));
        }
        assert_eq!(count(&store, "SELECT count(*) FROM events"), 0);
    }

    #[test]
    fn browser_rows_never_affect_the_open_shell_row() {
        let (store, mut log, _) = setup();
        let shell = crate::events::ShellFocus {
            wm_class: Some("firefox".into()),
            title: Some("Gmail — Mozilla Firefox".into()),
            window_id: Some(1),
            hidden: false,
            hidden_reason: None,
            ts_ms: NOW,
        };
        log.on_shell_focus(&store, &shell).unwrap();
        log.on_browser(&store, &focus("Work", "Gmail", "", NOW + 50))
            .unwrap();
        log.on_browser(&store, &blur("Work", NOW + 900)).unwrap();
        let mut again = shell.clone();
        again.ts_ms = NOW + 1_000;
        assert!(matches!(
            log.on_shell_focus(&store, &again).unwrap(),
            crate::events::FocusOutcome::Extended { .. }
        ));
    }
}
