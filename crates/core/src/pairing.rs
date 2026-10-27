//! Pairing allow-list for browser-extension profiles (spec "profile identity
//! and pairing", D9 token handling).
//!
//! Each extension profile generates a token (32 random bytes as 64 hex
//! characters) and sends it with every message. The allow-list
//! (`browser_profiles`) stores only `sha256(token)` in hex, never the token,
//! and the token is never logged ([`PairingToken`] redacts its `Debug`).
//!
//! * An unknown token is inserted as **pending** at its first observation,
//!   with the browser the native host reported and the profile's name; the
//!   Privacy & Browser Rules view lists it ([`pending`]) with Approve and
//!   Ignore. Its events are never stored.
//! * [`approve`]: from then on its events are stored and count as work for
//!   the capture gate. A profile whose bound browser is empty or unmapped
//!   cannot be approved ([`PairingError::UnsupportedBrowser`]). Approving a
//!   profile whose browser and name an approved profile already has (after
//!   the extension's Reset pairing) supersedes that one: it is revoked.
//! * [`rename`] (ruling S12, spec 407) drops the token: the row is deleted,
//!   so the extension's next message asks to pair again under the name it
//!   then sends and must be approved again.
//! * [`ignore`]: hidden from [`pending`] (listed by [`ignored`], and
//!   [`approve`] still works); its events are still dropped.
//! * [`revoke`] is final: later events with that token are
//!   [`TokenStatus::Revoked`] and never stored. To pair again the extension
//!   needs a new token: its options page has **Reset pairing** (S6 copy:
//!   "To pair this profile again, open the WorkLens extension's options and
//!   choose Reset pairing"), after which it asks to pair as a new pending
//!   profile. Reset pairing on a profile that is still approved works the
//!   same way: approving the new request supersedes (revokes) the old one.
//!
//! **Browser binding (rulings S2, S9).** `browser_profiles.browser` is set
//! at the first observation (cut to [`MAX_BROWSER_BYTES`]) and never
//! changes. [`admit`] passes an approved profile's message on (with the
//! bound browser) only when the browser reported now is of the same
//! [`BrowserFamily`](crate::rules::browser_title::BrowserFamily) (every
//! browser is its own); otherwise (another family, unknown or unmapped
//! browser) it is [`Admission::WrongBrowser`]: dropped, never stored or
//! gated (fail closed).
//!
//! The profile name is checked (trimmed, non-empty, cut to
//! [`MAX_PROFILE_NAME_BYTES`]) only when a token is first inserted.
//!
//! # For S6 (feeding the session)
//!
//! For every focus or blur message the IPC listener delivers, build an
//! [`ExtensionMessage`] (the connection's `hostHello.browser`, the message's
//! `profile`, its `token` parsed with [`PairingToken::parse`], kind, url,
//! title, ts) and call `Session::on_extension`. It runs [`admit`] and the
//! event log and gate under the session lock; an approved profile's event is
//! ingested, a pending one comes back as `BrowserOutcome::PairingRequest`
//! (refresh the "Profiles asking to pair" list), an ignored or revoked one
//! as `None`. A message whose token or profile is missing or malformed is
//! dropped by S6 (the extension sends nothing until it is named as work).
//! The Privacy view calls `Session::{pending_profiles, ignored_profiles,
//! approved_profiles, approve_profile, ignore_profile, revoke_profile,
//! rename_profile}`. Revoke and rename also end the profile's open browser
//! row at that instant and drop its events from the gate.

use std::collections::HashSet;
use std::fmt;
use std::sync::{Mutex, OnceLock};

use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::events::browser::{BrowserEvent, BrowserKind, clean_url};
use crate::events::truncate_utf8;
use crate::rules::browser_title::browser_family;
use crate::secret::Secret;
use crate::store::{Store, StoreError};
use crate::time::Millis;

/// Profile names (from the extension or a rename) are cut to this many bytes.
pub const MAX_PROFILE_NAME_BYTES: usize = 256;
/// The stored browser name is cut to this many bytes.
pub const MAX_BROWSER_BYTES: usize = 64;
/// Hex characters in a pairing token (32 bytes).
pub const TOKEN_HEX_LEN: usize = 64;

/// A profile's pairing token: 32 random bytes as 64 hex characters. Upper
/// case is accepted and folded to lower case. `Debug` never shows it.
#[derive(Clone)]
pub struct PairingToken(Secret<String>);

impl fmt::Debug for PairingToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PairingToken").field(&self.0).finish()
    }
}

impl PairingToken {
    /// Exactly [`TOKEN_HEX_LEN`] ASCII hex characters, else
    /// [`PairingError::InvalidToken`].
    pub fn parse(raw: &str) -> Result<Self, PairingError> {
        if raw.len() != TOKEN_HEX_LEN || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(PairingError::InvalidToken);
        }
        Ok(Self(Secret::new(raw.to_ascii_lowercase())))
    }

    /// `sha256` of the (lower-case) token string, as lower-case hex.
    fn sha256_hex(&self) -> String {
        Sha256::digest(self.0.expose().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// Where a token stands in the allow-list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenStatus {
    /// Approved: events are stored and count as work for the gate.
    Approved,
    /// Asking to pair: listed by [`pending`]; events dropped.
    Pending,
    /// The user ignored the request: not listed; events dropped.
    Ignored,
    /// Revoked (final): events dropped.
    Revoked,
}

/// One allow-list row, without its token hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserProfile {
    pub id: i64,
    /// The browser the native host reported at the first observation (empty
    /// when it reported none).
    pub browser: String,
    pub name: String,
    pub first_seen: Millis,
    pub status: TokenStatus,
}

#[derive(Debug, thiserror::Error)]
pub enum PairingError {
    #[error("pairing token is not 64 hex characters")]
    InvalidToken,
    #[error("browser profile name is empty")]
    EmptyName,
    /// The profile's browser is unknown or not supported, so it could never
    /// authorise a window: it cannot be approved.
    #[error("this profile's browser is not supported; it cannot be approved")]
    UnsupportedBrowser,
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for PairingError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e.into())
    }
}

/// Trimmed and cut to [`MAX_PROFILE_NAME_BYTES`]; empty is an error.
fn clean_name(name: &str) -> Result<&str, PairingError> {
    let name = truncate_utf8(name.trim(), MAX_PROFILE_NAME_BYTES).trim_end();
    if name.is_empty() {
        Err(PairingError::EmptyName)
    } else {
        Ok(name)
    }
}

const PROFILE_COLUMNS: &str = "id, browser, name, first_seen, approved_at, ignored_at, revoked_at";

fn profile_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<BrowserProfile> {
    let approved: Option<Millis> = r.get(4)?;
    let ignored: Option<Millis> = r.get(5)?;
    let revoked: Option<Millis> = r.get(6)?;
    let status = if revoked.is_some() {
        TokenStatus::Revoked
    } else if approved.is_some() {
        TokenStatus::Approved
    } else if ignored.is_some() {
        TokenStatus::Ignored
    } else {
        TokenStatus::Pending
    };
    Ok(BrowserProfile {
        id: r.get(0)?,
        browser: r.get(1)?,
        name: r.get(2)?,
        first_seen: r.get(3)?,
        status,
    })
}

fn row_by_hash(store: &Store, hash: &str) -> Result<Option<BrowserProfile>, PairingError> {
    Ok(store
        .conn()
        .query_row(
            &format!("SELECT {PROFILE_COLUMNS} FROM browser_profiles WHERE token_sha256 = ?1"),
            params![hash],
            profile_row,
        )
        .optional()?)
}

/// The token's row, inserting it as pending (bound to `browser`, named
/// `profile_name`) when unknown. A known token's row is never changed here,
/// and its message's name is not checked (only an insert needs one).
fn observe_row(
    store: &Store,
    browser: &str,
    profile_name: &str,
    token: &PairingToken,
    at: Millis,
) -> Result<BrowserProfile, PairingError> {
    let hash = token.sha256_hex();
    if let Some(row) = row_by_hash(store, &hash)? {
        return Ok(row);
    }
    let name = clean_name(profile_name)?;
    let browser = truncate_utf8(browser.trim(), MAX_BROWSER_BYTES).trim_end();
    store.conn().execute(
        "INSERT INTO browser_profiles (browser, name, token_sha256, first_seen)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (token_sha256) DO NOTHING",
        params![browser, name, hash, at],
    )?;
    let row = row_by_hash(store, &hash)?.ok_or(PairingError::Store(StoreError::Corrupt(
        "browser profile row vanished after insert".into(),
    )))?;
    // Never the token or the name: the id and browser are enough.
    tracing::info!(profile_id = row.id, browser = %row.browser, "browser profile asks to pair");
    Ok(row)
}

/// The token's status; an unknown token is inserted as pending, bound to
/// `browser` (as the native host reported it) and named `profile_name`.
/// Nothing else about a known token changes. Never stores events.
pub fn observe(
    store: &Store,
    browser: &str,
    profile_name: &str,
    token: &PairingToken,
    at: Millis,
) -> Result<TokenStatus, PairingError> {
    Ok(observe_row(store, browser, profile_name, token, at)?.status)
}

/// One allow-list row by id.
pub fn profile(store: &Store, id: i64) -> Result<Option<BrowserProfile>, PairingError> {
    Ok(store
        .conn()
        .query_row(
            &format!("SELECT {PROFILE_COLUMNS} FROM browser_profiles WHERE id = ?1"),
            params![id],
            profile_row,
        )
        .optional()?)
}

/// Approve a pending or ignored profile. False when unknown, already
/// approved or revoked; [`PairingError::UnsupportedBrowser`] when its bound
/// browser is empty or has no family (it could never authorise a window).
///
/// Approving a profile whose browser and name an approved profile already
/// has ([`superseded_by`]; e.g. after Reset pairing in the extension)
/// supersedes it: the old row is revoked in the same transaction, so its
/// token's events are refused from then on. `Session::approve_profile` also
/// ends the old profile's open browser rows and drops its gate events (the
/// revoke path).
pub fn approve(store: &Store, id: i64, at: Millis) -> Result<bool, PairingError> {
    let Some(row) = profile(store, id)? else {
        return Ok(false);
    };
    if !matches!(row.status, TokenStatus::Pending | TokenStatus::Ignored) {
        return Ok(false);
    }
    if browser_family(&row.browser).is_none() {
        return Err(PairingError::UnsupportedBrowser);
    }
    let old = superseded_by(store, id)?;
    let tx = store.conn().unchecked_transaction()?;
    if let Some(old) = old {
        tx.execute(
            "UPDATE browser_profiles SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL",
            params![old, at],
        )?;
        // Never the token or the name.
        tracing::info!(profile_id = old, by = id, "browser profile superseded");
    }
    let n = tx.execute(
        "UPDATE browser_profiles SET approved_at = ?2, ignored_at = NULL
         WHERE id = ?1 AND approved_at IS NULL AND revoked_at IS NULL",
        params![id, at],
    )?;
    tx.commit()?;
    Ok(n > 0)
}

/// The approved profile that approving `id` would supersede: another
/// approved, unrevoked profile with the same browser (trimmed, any case) and
/// name, the gate's and the event log's profile key. `None` when there is
/// none or `id` is not a pending or ignored profile.
pub fn superseded_by(store: &Store, id: i64) -> Result<Option<i64>, PairingError> {
    let Some(row) = profile(store, id)? else {
        return Ok(None);
    };
    if !matches!(row.status, TokenStatus::Pending | TokenStatus::Ignored) {
        return Ok(None);
    }
    let key = |p: &BrowserProfile| {
        (
            p.browser.trim().to_ascii_lowercase(),
            p.name.trim().to_owned(),
        )
    };
    Ok(approved(store)?
        .into_iter()
        .find(|p| p.id != id && key(p) == key(&row))
        .map(|p| p.id))
}

/// Ignore a pending request: it leaves [`pending`]. False unless pending.
pub fn ignore(store: &Store, id: i64, at: Millis) -> Result<bool, PairingError> {
    let n = store.conn().execute(
        "UPDATE browser_profiles SET ignored_at = ?2
         WHERE id = ?1 AND approved_at IS NULL AND ignored_at IS NULL AND revoked_at IS NULL",
        params![id, at],
    )?;
    Ok(n > 0)
}

/// Revoke a profile for good: its later events are dropped. False when
/// unknown or already revoked.
pub fn revoke(store: &Store, id: i64, at: Millis) -> Result<bool, PairingError> {
    let n = store.conn().execute(
        "UPDATE browser_profiles SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL",
        params![id, at],
    )?;
    Ok(n > 0)
}

/// The Privacy view's Rename (ruling S12, spec 407): the app cannot rename
/// the extension's profile, so it drops the token — the row is deleted, not
/// revoked. The extension's next message (under the name it then sends,
/// which the user sets in its options page) asks to pair again and must be
/// approved again. False when unknown or revoked (a revoke stays final).
pub fn rename(store: &Store, id: i64) -> Result<bool, PairingError> {
    let n = store.conn().execute(
        "DELETE FROM browser_profiles WHERE id = ?1 AND revoked_at IS NULL",
        params![id],
    )?;
    Ok(n > 0)
}

fn list(store: &Store, filter: &str) -> Result<Vec<BrowserProfile>, PairingError> {
    let mut stmt = store.conn().prepare(&format!(
        "SELECT {PROFILE_COLUMNS} FROM browser_profiles WHERE {filter} ORDER BY first_seen, id"
    ))?;
    let rows = stmt.query_map([], profile_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Profiles asking to pair (not approved, ignored or revoked), oldest first.
pub fn pending(store: &Store) -> Result<Vec<BrowserProfile>, PairingError> {
    list(
        store,
        "approved_at IS NULL AND ignored_at IS NULL AND revoked_at IS NULL",
    )
}

/// Ignored requests, oldest first (the Privacy view can approve them).
pub fn ignored(store: &Store) -> Result<Vec<BrowserProfile>, PairingError> {
    list(
        store,
        "ignored_at IS NOT NULL AND approved_at IS NULL AND revoked_at IS NULL",
    )
}

/// Approved, unrevoked profiles, oldest first.
pub fn approved(store: &Store) -> Result<Vec<BrowserProfile>, PairingError> {
    list(store, "approved_at IS NOT NULL AND revoked_at IS NULL")
}

/// One focus or blur message from an extension profile, as S6 receives it
/// from the IPC listener. `Debug` hides the token, the title (only its
/// length) and the URL's query, fragment and userinfo.
#[derive(Clone)]
pub struct ExtensionMessage {
    /// The connection's `hostHello.browser`; `None` when it sent none.
    pub browser: Option<String>,
    /// The profile name the extension sends.
    pub profile: String,
    pub token: PairingToken,
    pub kind: BrowserKind,
    pub url: Option<String>,
    pub title: Option<String>,
    pub ts_ms: Millis,
}

impl fmt::Debug for ExtensionMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtensionMessage")
            .field("browser", &self.browser)
            .field("profile", &self.profile)
            .field("token", &self.token)
            .field("kind", &self.kind)
            .field("url", &clean_url(self.url.as_deref()))
            .field("title_len", &self.title.as_ref().map(String::len))
            .field("ts_ms", &self.ts_ms)
            .finish()
    }
}

/// The (profile, reported browser) pairs already warned about (ruling S11:
/// warn once per pair, not on every event). The app uses one set per
/// process ([`admit`]); a test passes its own to [`admit_with`].
#[derive(Debug, Default)]
pub(crate) struct MismatchWarnings(Mutex<HashSet<(i64, String)>>);

impl MismatchWarnings {
    /// True the first time profile `id` is seen reported from `reported`.
    fn first(&self, id: i64, reported: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((id, reported.to_owned()))
    }

    /// How many pairs were warned about.
    #[cfg(test)]
    fn warned(&self) -> usize {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

/// The process's set.
fn process_warnings() -> &'static MismatchWarnings {
    static SEEN: OnceLock<MismatchWarnings> = OnceLock::new();
    SEEN.get_or_init(MismatchWarnings::default)
}

/// What [`admit`] decided for one extension message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    /// Hand `event` to `EventLog::on_browser`: an approved profile's event
    /// (`token_ok`) or a pending one's (not stored; a pairing request).
    Event {
        status: TokenStatus,
        event: BrowserEvent,
    },
    /// Ignored or revoked: dropped, nothing stored.
    Refused { status: TokenStatus },
    /// Approved, but reported from another (or an unknown) browser family
    /// than the one it is bound to: dropped, nothing stored or gated.
    WrongBrowser { profile: String },
}

/// Look up (observing at `at`) the message's token and decide what to do
/// with it. An approved profile's message reported from another (or an
/// unknown) browser family than its bound one is
/// [`Admission::WrongBrowser`]: never stored or gated, warned once per
/// profile and reported browser per process (S11). The [`BrowserEvent`] of
/// an [`Admission::Event`] has `token_ok` only when
/// [`TokenStatus::Approved`] (then `browser` is the bound browser),
/// `profile` the allow-list name.
pub fn admit(store: &Store, msg: &ExtensionMessage, at: Millis) -> Result<Admission, PairingError> {
    admit_with(store, msg, at, process_warnings())
}

/// [`admit`] with the warn-once set `warnings`.
pub(crate) fn admit_with(
    store: &Store,
    msg: &ExtensionMessage,
    at: Millis,
    warnings: &MismatchWarnings,
) -> Result<Admission, PairingError> {
    let reported = msg.browser.as_deref().unwrap_or_default();
    let row = observe_row(store, reported, &msg.profile, &msg.token, at)?;
    let bound = browser_family(&row.browser);
    let browser =
        (bound.is_some() && bound == browser_family(reported)).then(|| row.browser.clone());
    if row.status == TokenStatus::Approved && browser.is_none() {
        if warnings.first(row.id, reported) {
            tracing::warn!(
                profile_id = row.id,
                bound = %row.browser,
                reported = %reported,
                code = "pairing_family_mismatch", "browser profile event from another or an unknown browser family is dropped; it cannot authorise windows"
            );
        }
        return Ok(Admission::WrongBrowser { profile: row.name });
    }
    let event = BrowserEvent {
        profile: row.name,
        browser,
        token_ok: row.status == TokenStatus::Approved,
        kind: msg.kind,
        url: msg.url.clone(),
        title: msg.title.clone(),
        ts_ms: msg.ts_ms,
    };
    Ok(match row.status {
        TokenStatus::Approved | TokenStatus::Pending => Admission::Event {
            status: row.status,
            event,
        },
        TokenStatus::Ignored | TokenStatus::Revoked => Admission::Refused { status: row.status },
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sha2::{Digest, Sha256};

    use super::*;
    use crate::events::EventLog;
    use crate::events::browser::BrowserOutcome;
    use crate::time::FakeClock;

    const NOW: Millis = 1_800_000_000_000;
    /// A well-formed token (64 hex characters).
    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    fn token(raw: &str) -> PairingToken {
        PairingToken::parse(raw).unwrap()
    }

    fn setup() -> (Store, EventLog) {
        let store = Store::open_in_memory().unwrap();
        let log = EventLog::new(Arc::new(FakeClock::new(NOW)));
        (store, log)
    }

    fn msg(browser: Option<&str>, raw: &str, kind: BrowserKind, ts: Millis) -> ExtensionMessage {
        ExtensionMessage {
            browser: browser.map(Into::into),
            profile: "Work".into(),
            token: token(raw),
            kind,
            url: Some("https://docs.example/d/1?secret=q".into()),
            title: (kind == BrowserKind::Focus).then(|| "Design doc".into()),
            ts_ms: ts,
        }
    }

    fn focus(raw: &str, ts: Millis) -> ExtensionMessage {
        msg(Some("chromium"), raw, BrowserKind::Focus, ts)
    }

    fn browser_rows(store: &Store) -> i64 {
        store
            .conn()
            .query_row(
                "SELECT count(*) FROM events WHERE source = 'browser'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// Admit `m`, expecting an event to hand to the log.
    fn admitted(store: &Store, m: &ExtensionMessage, at: Millis) -> (TokenStatus, BrowserEvent) {
        match admit(store, m, at).unwrap() {
            Admission::Event { status, event } => (status, event),
            other => panic!("expected an event, got {other:?}"),
        }
    }

    /// Admit `m` and hand the event to the log, as the session does.
    fn ingest(
        store: &Store,
        log: &mut EventLog,
        m: &ExtensionMessage,
    ) -> (TokenStatus, BrowserOutcome) {
        match admit(store, m, NOW).unwrap() {
            Admission::Event { status, event } => (status, log.on_browser(store, &event).unwrap()),
            other => panic!("expected an event, got {other:?}"),
        }
    }

    fn only_pending(store: &Store) -> BrowserProfile {
        let p = pending(store).unwrap();
        assert_eq!(p.len(), 1, "{p:?}");
        p.into_iter().next().unwrap()
    }

    #[test]
    fn unknown_token_is_inserted_pending_and_listed_once() {
        let (store, _) = setup();
        let t = token(TOKEN);
        assert_eq!(
            observe(&store, "chromium", "Work", &t, NOW).unwrap(),
            TokenStatus::Pending
        );
        // Seen again (another name or browser): the same row, unchanged.
        assert_eq!(
            observe(&store, "brave", "Renamed", &t, NOW + 5).unwrap(),
            TokenStatus::Pending
        );
        let p = only_pending(&store);
        assert_eq!(
            (p.browser.as_str(), p.name.as_str(), p.first_seen, p.status),
            ("chromium", "Work", NOW, TokenStatus::Pending)
        );
    }

    #[test]
    fn only_the_sha256_of_the_token_is_stored() {
        let (store, _) = setup();
        observe(&store, "chromium", " Work ", &token(TOKEN), NOW).unwrap();
        let want: String = Sha256::digest(TOKEN.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let (hash, name): (String, String) = store
            .conn()
            .query_row("SELECT token_sha256, name FROM browser_profiles", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(hash, want);
        assert_eq!(name, "Work", "the name is trimmed");
        let leaked: i64 = store
            .conn()
            .query_row(
                "SELECT count(*) FROM browser_profiles
                 WHERE instr(token_sha256 || browser || name, ?1) > 0",
                [TOKEN],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(leaked, 0);
    }

    #[test]
    fn an_upper_case_token_is_the_same_token() {
        let (store, _) = setup();
        observe(&store, "chromium", "Work", &token(TOKEN), NOW).unwrap();
        observe(
            &store,
            "chromium",
            "Work",
            &token(&TOKEN.to_uppercase()),
            NOW,
        )
        .unwrap();
        assert_eq!(pending(&store).unwrap().len(), 1);
    }

    #[test]
    fn malformed_tokens_and_empty_names_are_rejected_without_a_row() {
        let (store, _) = setup();
        for raw in [
            "",
            &TOKEN[..63],
            &format!("{TOKEN}0"),
            &format!("{}g", &TOKEN[..63]),
            &format!(" {}", &TOKEN[..63]),
        ] {
            assert!(
                matches!(PairingToken::parse(raw), Err(PairingError::InvalidToken)),
                "{raw:?}"
            );
        }
        for name in ["", "   "] {
            assert!(matches!(
                observe(&store, "chromium", name, &token(TOKEN), NOW),
                Err(PairingError::EmptyName)
            ));
        }
        assert!(pending(&store).unwrap().is_empty());
    }

    #[test]
    fn debug_output_never_shows_the_token_or_the_url_query() {
        let m = focus(TOKEN, NOW);
        for out in [
            format!("{:?}", m.token),
            format!("{m:?}"),
            format!("{m:#?}"),
        ] {
            assert!(!out.contains(TOKEN), "{out}");
            assert!(!out.contains("secret=q"), "{out}");
            assert!(!out.contains("Design doc"), "title shown: {out}");
        }
        assert!(format!("{m:?}").contains("https://docs.example/d/1"));
        assert!(format!("{m:?}").contains("title_len: Some(10)"));
    }

    #[test]
    fn a_pending_profile_is_a_pairing_request_and_nothing_is_stored() {
        let (store, mut log) = setup();
        for kind in [BrowserKind::Focus, BrowserKind::Blur] {
            let (status, out) = ingest(&store, &mut log, &msg(Some("chromium"), TOKEN, kind, NOW));
            assert_eq!(status, TokenStatus::Pending);
            assert_eq!(
                out,
                BrowserOutcome::PairingRequest {
                    profile: "Work".into()
                }
            );
        }
        assert_eq!(browser_rows(&store), 0);
    }

    #[test]
    fn approving_a_profile_stores_its_later_events() {
        let (store, mut log) = setup();
        ingest(&store, &mut log, &focus(TOKEN, NOW - 10));
        let id = only_pending(&store).id;
        assert!(approve(&store, id, NOW).unwrap());
        assert!(pending(&store).unwrap().is_empty());
        let (status, out) = ingest(&store, &mut log, &focus(TOKEN, NOW));
        assert_eq!(status, TokenStatus::Approved);
        assert!(
            matches!(out, BrowserOutcome::Stored { for_gate: true, .. }),
            "{out:?}"
        );
        assert_eq!(browser_rows(&store), 1);
        let approved = approved(&store).unwrap();
        assert_eq!(approved.len(), 1);
        assert_eq!(
            (approved[0].id, approved[0].status),
            (id, TokenStatus::Approved)
        );
        // Another token is still unknown.
        let (status, _) = ingest(&store, &mut log, &focus(OTHER, NOW + 1));
        assert_eq!(status, TokenStatus::Pending);
        assert_eq!(browser_rows(&store), 1);
    }

    #[test]
    fn revoking_stops_the_profiles_events_for_good() {
        let (store, mut log) = setup();
        observe(&store, "chromium", "Work", &token(TOKEN), NOW).unwrap();
        let id = only_pending(&store).id;
        approve(&store, id, NOW).unwrap();
        ingest(&store, &mut log, &focus(TOKEN, NOW));
        assert_eq!(browser_rows(&store), 1);

        assert!(revoke(&store, id, NOW + 1).unwrap());
        assert_eq!(
            admit(&store, &focus(TOKEN, NOW + 2), NOW + 2).unwrap(),
            Admission::Refused {
                status: TokenStatus::Revoked
            }
        );
        let _ = &mut log;
        assert_eq!(browser_rows(&store), 1, "nothing stored after the revoke");
        // Revoked is final: not listed, not approvable, not asking again.
        assert!(pending(&store).unwrap().is_empty());
        assert!(approved(&store).unwrap().is_empty());
        assert!(!approve(&store, id, NOW + 3).unwrap());
        assert_eq!(
            observe(&store, "chromium", "Work", &token(TOKEN), NOW + 4).unwrap(),
            TokenStatus::Revoked
        );
        assert!(!revoke(&store, id, NOW + 5).unwrap());
        // A request revoked before approval cannot be approved either.
        observe(&store, "chromium", "Other", &token(OTHER), NOW).unwrap();
        let other = only_pending(&store).id;
        assert!(revoke(&store, other, NOW + 6).unwrap());
        assert!(!approve(&store, other, NOW + 7).unwrap());
        assert_eq!(
            observe(&store, "chromium", "Other", &token(OTHER), NOW + 8).unwrap(),
            TokenStatus::Revoked
        );
    }

    #[test]
    fn ignoring_hides_the_request_from_pending() {
        let (store, _) = setup();
        observe(&store, "chromium", "Personal", &token(TOKEN), NOW).unwrap();
        let id = only_pending(&store).id;
        assert!(ignore(&store, id, NOW + 1).unwrap());
        assert!(pending(&store).unwrap().is_empty());
        assert_eq!(
            admit(&store, &focus(TOKEN, NOW + 2), NOW + 2).unwrap(),
            Admission::Refused {
                status: TokenStatus::Ignored
            }
        );
        assert_eq!(browser_rows(&store), 0);
        assert!(pending(&store).unwrap().is_empty(), "still hidden");
        // An approved profile cannot be ignored.
        observe(&store, "chromium", "Work", &token(OTHER), NOW).unwrap();
        let other = only_pending(&store).id;
        approve(&store, other, NOW).unwrap();
        assert!(!ignore(&store, other, NOW).unwrap());
    }

    #[test]
    fn renaming_drops_the_token_so_the_profile_must_pair_again() {
        let (store, mut log) = setup();
        observe(&store, "chromium", "Work", &token(TOKEN), NOW).unwrap();
        let id = only_pending(&store).id;
        approve(&store, id, NOW).unwrap();
        assert!(rename(&store, id).unwrap());
        assert_eq!(profile(&store, id).unwrap(), None, "the row is gone");
        assert!(approved(&store).unwrap().is_empty());
        // The extension's next message, under its new name, asks to pair.
        let mut m = focus(TOKEN, NOW + 1);
        m.profile = "Client A".into();
        let (status, out) = ingest(&store, &mut log, &m);
        assert_eq!(status, TokenStatus::Pending);
        assert_eq!(
            out,
            BrowserOutcome::PairingRequest {
                profile: "Client A".into()
            }
        );
        assert_eq!(browser_rows(&store), 0);
        let again = only_pending(&store);
        assert_ne!(again.id, id);
        assert_eq!((again.name.as_str(), again.first_seen), ("Client A", NOW));
        // A revoked or unknown profile cannot be renamed (a revoke stays final).
        revoke(&store, again.id, NOW + 2).unwrap();
        assert!(!rename(&store, again.id).unwrap());
        assert!(!rename(&store, 999).unwrap());
        assert_eq!(
            observe(&store, "chromium", "Client A", &token(TOKEN), NOW + 3).unwrap(),
            TokenStatus::Revoked
        );
    }

    #[test]
    fn a_profile_is_bound_to_the_browser_family_it_paired_from() {
        let (store, _) = setup();
        observe(&store, "zen", "Work", &token(TOKEN), NOW).unwrap();
        approve(&store, only_pending(&store).id, NOW).unwrap();
        let admit_from =
            |b: Option<&str>| admit(&store, &msg(b, TOKEN, BrowserKind::Focus, NOW), NOW).unwrap();
        // Same family: an approved event bound to the browser it paired from.
        for b in ["zen", "zen-bin"] {
            match admit_from(Some(b)) {
                Admission::Event { status, event } => {
                    assert_eq!(status, TokenStatus::Approved, "{b}");
                    assert!(event.token_ok, "{b}");
                    assert_eq!(event.browser.as_deref(), Some("zen"), "{b}");
                }
                other => panic!("{b}: {other:?}"),
            }
        }
        // Another family (another Firefox-based browser too, S9) or
        // unknown: dropped, never an event to store or gate.
        for b in [
            Some("firefox"),
            Some("chromium"),
            Some("thorium-browser"),
            None,
        ] {
            assert_eq!(
                admit_from(b),
                Admission::WrongBrowser {
                    profile: "Work".into()
                },
                "{b:?}"
            );
        }
        assert_eq!(approved(&store).unwrap()[0].browser, "zen");
    }

    #[test]
    fn a_family_mismatch_is_warned_once_per_profile_and_reported_browser() {
        let (store, _) = setup();
        let mut ids = Vec::new();
        for (raw, name) in [(TOKEN, "Work"), (OTHER, "Work 2")] {
            observe(&store, "firefox", name, &token(raw), NOW).unwrap();
            let id = pending(&store).unwrap()[0].id;
            assert!(approve(&store, id, NOW).unwrap());
            ids.push(id);
        }
        // This test's own warn-once set: other tests cannot have seen these
        // pairs, whatever they report.
        let warnings = MismatchWarnings::default();
        let from = |raw: &str, b: &str| {
            admit_with(
                &store,
                &msg(Some(b), raw, BrowserKind::Focus, NOW),
                NOW,
                &warnings,
            )
            .unwrap();
        };
        let out = crate::test_logs::logs_of(|| {
            for _ in 0..3 {
                from(TOKEN, "chromium-s11-a");
            }
            from(TOKEN, "chromium-s11-b");
            from(OTHER, "chromium-s11-a");
            from(OTHER, "chromium-s11-a");
            from(TOKEN, "firefox");
        });
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| l.contains("cannot authorise windows"))
            .collect();
        assert_eq!(warnings.warned(), 3, "three pairs");
        assert_eq!(lines.len(), 3, "{out}");
        assert!(lines.iter().all(|l| l.contains("WARN")), "{out}");
        assert!(!out.contains(TOKEN) && !out.contains(OTHER), "{out}");
        assert!(out.contains(&format!("profile_id={}", ids[1])), "{out}");
    }

    #[test]
    fn a_profile_of_an_unknown_or_unmapped_browser_cannot_be_approved() {
        let (store, _) = setup();
        for (browser, raw) in [(None, TOKEN), (Some("thorium-browser"), OTHER)] {
            let m = msg(browser, raw, BrowserKind::Focus, NOW);
            admit(&store, &m, NOW).unwrap();
            let p = pending(&store)
                .unwrap()
                .into_iter()
                .find(|p| p.browser == browser.unwrap_or_default())
                .unwrap();
            assert!(
                matches!(
                    approve(&store, p.id, NOW),
                    Err(PairingError::UnsupportedBrowser)
                ),
                "{browser:?}"
            );
            let (status, ev) = admitted(&store, &m, NOW);
            assert_eq!((status, ev.token_ok), (TokenStatus::Pending, false));
        }
        assert_eq!(pending(&store).unwrap().len(), 2, "still asking");
    }

    #[test]
    fn a_known_token_is_admitted_whatever_name_it_sends() {
        let (store, _) = setup();
        observe(&store, "chromium", "Work", &token(TOKEN), NOW).unwrap();
        approve(&store, only_pending(&store).id, NOW).unwrap();
        let mut m = focus(TOKEN, NOW);
        m.profile = "   ".into();
        let (status, ev) = admitted(&store, &m, NOW);
        assert_eq!(
            (status, ev.profile.as_str()),
            (TokenStatus::Approved, "Work")
        );
        assert_eq!(
            observe(&store, "chromium", "", &token(TOKEN), NOW).unwrap(),
            TokenStatus::Approved
        );
    }

    #[test]
    fn ignored_requests_are_listed_and_can_still_be_approved() {
        let (store, _) = setup();
        observe(&store, "chromium", "Work", &token(TOKEN), NOW).unwrap();
        let id = only_pending(&store).id;
        ignore(&store, id, NOW + 1).unwrap();
        let listed = ignored(&store).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].id, listed[0].status), (id, TokenStatus::Ignored));
        assert!(approve(&store, id, NOW + 2).unwrap());
        assert!(ignored(&store).unwrap().is_empty());
        assert_eq!(approved(&store).unwrap()[0].id, id);
    }

    #[test]
    fn approving_a_same_named_profile_supersedes_the_approved_one() {
        const THIRD: &str = "1111111111111111111111111111111111111111111111111111111111111111";
        let (store, _) = setup();
        observe(&store, "firefox", "Work", &token(TOKEN), NOW).unwrap();
        let old = only_pending(&store).id;
        assert!(approve(&store, old, NOW).unwrap());
        // Reset pairing in the extension: the same profile, a new token.
        observe(&store, "Firefox ", "Work", &token(OTHER), NOW + 1).unwrap();
        observe(&store, "zen", "Work", &token(THIRD), NOW + 2).unwrap();
        let pending_ids: Vec<i64> = pending(&store).unwrap().iter().map(|p| p.id).collect();
        let (new, zen) = (pending_ids[0], pending_ids[1]);
        assert_eq!(superseded_by(&store, new).unwrap(), Some(old));
        assert_eq!(superseded_by(&store, zen).unwrap(), None, "another browser");
        assert!(approve(&store, new, NOW + 3).unwrap());
        assert_eq!(
            profile(&store, old).unwrap().unwrap().status,
            TokenStatus::Revoked
        );
        assert_eq!(
            profile(&store, new).unwrap().unwrap().status,
            TokenStatus::Approved
        );
        // The old token's events are refused from now on.
        assert_eq!(
            admit(&store, &focus(TOKEN, NOW + 4), NOW + 4).unwrap(),
            Admission::Refused {
                status: TokenStatus::Revoked
            }
        );
        // Another browser may use the same name without superseding.
        assert!(approve(&store, zen, NOW + 5).unwrap());
        assert_eq!(
            profile(&store, new).unwrap().unwrap().status,
            TokenStatus::Approved
        );
        assert_eq!(approved(&store).unwrap().len(), 2);
    }

    #[test]
    fn non_ascii_browsers_names_and_titles_never_panic() {
        let (store, _) = setup();
        let pwa_like = format!("chrome-{}\u{e9}", "a".repeat(31));
        let mut m = msg(Some(&pwa_like), TOKEN, BrowserKind::Focus, NOW);
        m.profile = format!("{}\u{1F600}", "W".repeat(255));
        m.title = Some("\u{e9}".repeat(3000));
        m.url = Some(format!(
            "https://\u{e9}.test/{}?q=\u{e9}",
            "\u{20ac}".repeat(1000)
        ));
        let _ = format!("{m:?}");
        admit(&store, &m, NOW).unwrap();
        let p = only_pending(&store);
        assert!(p.name.len() <= MAX_PROFILE_NAME_BYTES);
        assert!(approve(&store, p.id, NOW).unwrap());
        let (status, _) = admitted(&store, &m, NOW);
        assert_eq!(status, TokenStatus::Approved);
    }

    #[test]
    fn the_stored_browser_is_cut_to_64_bytes_on_a_char_boundary() {
        let (store, _) = setup();
        // 63 ASCII bytes then a 2-byte char straddling the limit.
        let long = format!("{}\u{e9}tail", "b".repeat(63));
        observe(&store, &long, "Work", &token(TOKEN), NOW).unwrap();
        let p = only_pending(&store);
        assert_eq!(p.browser, "b".repeat(63));
        let exact = "c".repeat(64);
        observe(&store, &format!("{exact}d"), "Work", &token(OTHER), NOW).unwrap();
        assert!(pending(&store).unwrap().iter().any(|p| p.browser == exact));
    }
}
