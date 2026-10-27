//! Draft store: insert, edit, latest, finalize, unfinalize, Yesterday's Ref
//! and its per-day override.

use chrono::NaiveDate;

use super::model::{EodDraft, EodItem};
use crate::store::{Store, StoreError};
use crate::time::Millis;

/// A draft row as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDraft {
    pub id: i64,
    pub day: NaiveDate,
    pub created_at_ms: Millis,
    pub draft: EodDraft,
    pub model: Option<String>,
    pub finalized_at_ms: Option<Millis>,
    pub yesterday_ref: Option<String>,
}

const COLS: &str = "id, day, created_at, content, model, finalized_at, yesterday_ref";

fn day_text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

fn row_to_stored(r: &rusqlite::Row<'_>) -> Result<StoredDraft, StoreError> {
    let day_s: String = r.get(1)?;
    let content: String = r.get(3)?;
    let day = day_s
        .parse::<NaiveDate>()
        .map_err(|e| StoreError::Corrupt(format!("draft day {day_s:?}: {e}")))?;
    let draft = serde_json::from_str(&content)
        .map_err(|e| StoreError::Corrupt(format!("draft content: {e}")))?;
    Ok(StoredDraft {
        id: r.get(0)?,
        day,
        created_at_ms: r.get(2)?,
        draft,
        model: r.get(4)?,
        finalized_at_ms: r.get(5)?,
        yesterday_ref: r.get(6)?,
    })
}

fn query_one(
    store: &Store,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Option<StoredDraft>, StoreError> {
    let mut stmt = store.conn().prepare(sql)?;
    let mut rows = stmt.query(params)?;
    match rows.next()? {
        Some(r) => row_to_stored(r).map(Some),
        None => Ok(None),
    }
}

/// Insert a new draft row for `day` and return its id.
pub fn insert_draft(
    store: &Store,
    day: NaiveDate,
    draft: &EodDraft,
    model: Option<&str>,
    yesterday_ref: Option<&str>,
    created_at_ms: Millis,
) -> Result<i64, StoreError> {
    let content = serde_json::to_string(draft)
        .map_err(|e| StoreError::Corrupt(format!("draft serialise: {e}")))?;
    store.conn().execute(
        "INSERT INTO eod_drafts(day, created_at, model, content, yesterday_ref) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![day_text(day), created_at_ms, model, content, yesterday_ref],
    )?;
    Ok(store.conn().last_insert_rowid())
}

/// The newest draft of `day` (`created_at DESC, id DESC`).
pub fn latest_draft(store: &Store, day: NaiveDate) -> Result<Option<StoredDraft>, StoreError> {
    query_one(
        store,
        &format!(
            "SELECT {COLS} FROM eod_drafts WHERE day = ?1 ORDER BY created_at DESC, id DESC LIMIT 1"
        ),
        [day_text(day)],
    )
}

/// The draft row `draft_id`, if any.
pub fn draft_by_id(store: &Store, draft_id: i64) -> Result<Option<StoredDraft>, StoreError> {
    query_one(
        store,
        &format!("SELECT {COLS} FROM eod_drafts WHERE id = ?1"),
        [draft_id],
    )
}

/// Mark `draft_id` finalized at `at_ms` and clear `finalized_at` on every other
/// row of the same day, atomically. Returns `Ok(false)` when the id is unknown.
pub fn finalize(store: &Store, draft_id: i64, at_ms: Millis) -> Result<bool, StoreError> {
    let tx = store.conn().unchecked_transaction()?;
    let day: Option<String> = match tx.query_row(
        "SELECT day FROM eod_drafts WHERE id = ?1",
        [draft_id],
        |r| r.get(0),
    ) {
        Ok(d) => Some(d),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(e.into()),
    };
    let Some(day) = day else {
        return Ok(false);
    };
    tx.execute(
        "UPDATE eod_drafts SET finalized_at = NULL WHERE day = ?1 AND id <> ?2",
        rusqlite::params![day, draft_id],
    )?;
    tx.execute(
        "UPDATE eod_drafts SET finalized_at = ?1 WHERE id = ?2",
        rusqlite::params![at_ms, draft_id],
    )?;
    tx.commit()?;
    Ok(true)
}

/// Test support: sets `finalized_at` of `draft_id` without clearing the
/// other rows of its day, so a day can hold two finalized rows (as an
/// import or an older build could leave it). Returns `Ok(false)` for an
/// unknown id.
#[cfg(any(test, feature = "test-util"))]
pub fn set_finalized_at_unchecked(
    store: &Store,
    draft_id: i64,
    at_ms: Millis,
) -> Result<bool, StoreError> {
    let n = store.conn().execute(
        "UPDATE eod_drafts SET finalized_at = ?1 WHERE id = ?2",
        rusqlite::params![at_ms, draft_id],
    )?;
    Ok(n > 0)
}

/// Clear `finalized_at` on every row of `day`; returns the number of rows that
/// were finalized (0 for an empty day).
pub fn unfinalize(store: &Store, day: NaiveDate) -> Result<usize, StoreError> {
    let tx = store.conn().unchecked_transaction()?;
    let n = tx.execute(
        "UPDATE eod_drafts SET finalized_at = NULL WHERE day = ?1 AND finalized_at IS NOT NULL",
        [day_text(day)],
    )?;
    tx.commit()?;
    Ok(n)
}

/// The most recently finalized draft of a day strictly before `before_day`,
/// regardless of calendar gap; ties by `finalized_at` then id.
pub fn yesterday_ref(
    store: &Store,
    before_day: NaiveDate,
) -> Result<Option<StoredDraft>, StoreError> {
    query_one(
        store,
        &format!(
            "SELECT {COLS} FROM eod_drafts WHERE finalized_at IS NOT NULL AND day < ?1 \
             ORDER BY day DESC, finalized_at DESC, id DESC LIMIT 1"
        ),
        [day_text(before_day)],
    )
}

/// Replaces the content of `draft_id` (the user's edit in Report Studio).
/// Every other column, `finalized_at` included, is kept. Returns
/// `Ok(false)` when the id is unknown.
pub fn update_content(store: &Store, draft_id: i64, draft: &EodDraft) -> Result<bool, StoreError> {
    let content = serde_json::to_string(draft)
        .map_err(|e| StoreError::Corrupt(format!("draft serialise: {e}")))?;
    let n = store.conn().execute(
        "UPDATE eod_drafts SET content = ?1 WHERE id = ?2",
        rusqlite::params![content, draft_id],
    )?;
    Ok(n > 0)
}

/// Where the Yesterday's Ref of a day comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefSource {
    /// The user's edit, stored for that day.
    Override,
    /// [`reference_text`] of the finalized draft [`yesterday_ref`] found.
    Finalized {
        draft_id: i64,
        finalized_at_ms: Millis,
    },
}

/// The settings key of `day`'s Yesterday's Ref override.
fn override_key(day: NaiveDate) -> String {
    format!("yesterday_ref_override/{}", day_text(day))
}

/// The Yesterday's Ref override stored for `day`, if any (a blank stored
/// value reads as none).
pub fn yesterday_override(store: &Store, day: NaiveDate) -> Result<Option<String>, StoreError> {
    Ok(crate::settings::get_text(store, &override_key(day))?.filter(|t| !is_blank(t)))
}

/// Blank (whitespace-only) override text means "no override".
fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// Stores `text` as `day`'s Yesterday's Ref override (spec: "edit stored as
/// override for that day"). Blank (whitespace-only) text clears it.
pub fn set_yesterday_override(store: &Store, day: NaiveDate, text: &str) -> Result<(), StoreError> {
    if is_blank(text) {
        clear_yesterday_override(store, day)?;
        return Ok(());
    }
    crate::settings::set_text(store, &override_key(day), text)
}

/// "Reset to finalized": drops `day`'s override; whether one was stored.
pub fn clear_yesterday_override(store: &Store, day: NaiveDate) -> Result<bool, StoreError> {
    crate::settings::delete(store, &override_key(day))
}

/// The Yesterday's Ref pass 2 uses for `day`: the override stored for `day`
/// when set, else [`reference_text`] of [`yesterday_ref`]`(day)`; `None`
/// when neither exists.
pub fn effective_yesterday_ref(
    store: &Store,
    day: NaiveDate,
) -> Result<Option<(String, RefSource)>, StoreError> {
    let stored = yesterday_override(store, day)?;
    resolve_yesterday_ref(store, day, stored.as_deref())
}

/// The one Yesterday's Ref rule: `override_text` when given and not blank,
/// else [`reference_text`] of [`yesterday_ref`]`(day)`. Pass 2 calls it
/// with the override the caller read for the day (`Pass2Deps`);
/// [`effective_yesterday_ref`] with the stored one.
pub fn resolve_yesterday_ref(
    store: &Store,
    day: NaiveDate,
    override_text: Option<&str>,
) -> Result<Option<(String, RefSource)>, StoreError> {
    if let Some(text) = override_text.filter(|t| !is_blank(t)) {
        return Ok(Some((text.to_string(), RefSource::Override)));
    }
    Ok(yesterday_ref(store, day)?.map(|d| {
        (
            reference_text(&d.draft),
            RefSource::Finalized {
                draft_id: d.id,
                // `yesterday_ref` only returns finalized rows.
                finalized_at_ms: d.finalized_at_ms.unwrap_or(d.created_at_ms),
            },
        )
    }))
}

/// What [`reference_text`] writes for an empty section.
const NOTHING: &str = "nothing";

/// The canonical text form of a finalized draft used as Yesterday's Ref: one
/// line, `Done: a, b; In progress: c; Up next: d`. An empty section reads
/// `nothing`. Inside an item, `;` and `,` become ` -` (lossy) so the
/// separators stay unambiguous for [`pending_titles`].
pub fn reference_text(draft: &EodDraft) -> String {
    let section = |items: &[EodItem]| {
        let texts: Vec<String> = items
            .iter()
            .map(|i| {
                i.text
                    .replace([';', ','], " -")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|t| !t.is_empty())
            .collect();
        if texts.is_empty() {
            NOTHING.to_string()
        } else {
            texts.join(", ")
        }
    };
    format!(
        "Done: {}; In progress: {}; Up next: {}",
        section(&draft.done),
        section(&draft.in_progress),
        section(&draft.up_next)
    )
}

/// The "In progress" and "Up next" item texts of a [`reference_text`] line,
/// labels stripped; a section that reads `nothing` contributes none.
pub fn pending_titles(reference: &str) -> Vec<String> {
    let mut titles = Vec::new();
    for part in reference.split(';') {
        let Some((label, rest)) = part.trim().split_once(':') else {
            continue;
        };
        let label = label.trim().to_lowercase();
        if (label == "in progress" || label == "up next") && rest.trim() != NOTHING {
            titles.extend(
                rest.split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(String::from),
            );
        }
    }
    titles
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }
    fn draft(t: &str) -> EodDraft {
        EodDraft {
            done: vec![EodItem {
                text: t.into(),
                project_id: Some(1),
            }],
            ..Default::default()
        }
    }
    fn add(s: &Store, day: &str, t: &str, at: Millis) -> i64 {
        insert_draft(s, d(day), &draft(t), Some("m"), Some("ref"), at).unwrap()
    }
    fn finalized_ids(s: &Store, day: &str) -> Vec<i64> {
        let mut st = s
            .conn()
            .prepare(
                "SELECT id FROM eod_drafts WHERE day=?1 AND finalized_at IS NOT NULL ORDER BY id",
            )
            .unwrap();
        st.query_map([day], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn insert_and_latest_roundtrip_with_tiebreak() {
        let s = Store::open_in_memory().unwrap();
        assert!(latest_draft(&s, d("2026-10-22")).unwrap().is_none());
        let a = add(&s, "2026-10-22", "a", 100);
        let b = add(&s, "2026-10-22", "b", 100);
        add(&s, "2026-10-21", "other", 900);
        let l = latest_draft(&s, d("2026-10-22")).unwrap().unwrap();
        assert_eq!(l.id, b);
        assert!(b > a);
        assert_eq!(l.draft, draft("b"));
        assert_eq!(l.model.as_deref(), Some("m"));
        assert_eq!(l.yesterday_ref.as_deref(), Some("ref"));
        assert_eq!(l.created_at_ms, 100);
        assert_eq!(l.finalized_at_ms, None);
        assert_eq!(l.day, d("2026-10-22"));
    }

    #[test]
    fn draft_by_id_reads_one_row() {
        let s = Store::open_in_memory().unwrap();
        assert!(draft_by_id(&s, 1).unwrap().is_none());
        let a = add(&s, "2026-10-22", "a", 100);
        let b = add(&s, "2026-10-21", "b", 200);
        let got = draft_by_id(&s, b).unwrap().unwrap();
        assert_eq!(
            (got.id, got.day, got.created_at_ms),
            (b, d("2026-10-21"), 200)
        );
        assert_eq!(got.draft, draft("b"));
        assert_eq!(draft_by_id(&s, a).unwrap().unwrap().draft, draft("a"));
    }

    #[test]
    fn finalize_twice_same_day_keeps_only_latest() {
        let s = Store::open_in_memory().unwrap();
        let a = add(&s, "2026-10-22", "a", 1);
        let b = add(&s, "2026-10-22", "b", 2);
        assert!(finalize(&s, a, 10).unwrap());
        assert!(finalize(&s, b, 20).unwrap());
        assert_eq!(finalized_ids(&s, "2026-10-22"), vec![b]);
        assert_eq!(
            latest_draft(&s, d("2026-10-22"))
                .unwrap()
                .unwrap()
                .finalized_at_ms,
            Some(20)
        );
    }

    #[test]
    fn finalize_unknown_id_is_false_and_changes_nothing() {
        let s = Store::open_in_memory().unwrap();
        let a = add(&s, "2026-10-22", "a", 1);
        finalize(&s, a, 5).unwrap();
        assert!(!finalize(&s, 9999, 6).unwrap());
        assert_eq!(finalized_ids(&s, "2026-10-22"), vec![a]);
    }

    #[test]
    fn finalize_leaves_other_days_alone() {
        let s = Store::open_in_memory().unwrap();
        let a = add(&s, "2026-10-21", "a", 1);
        let b = add(&s, "2026-10-22", "b", 2);
        finalize(&s, a, 5).unwrap();
        finalize(&s, b, 6).unwrap();
        assert_eq!(finalized_ids(&s, "2026-10-21"), vec![a]);
    }

    #[test]
    fn weekend_gap_friday_is_mondays_ref() {
        let s = Store::open_in_memory().unwrap();
        let fri = add(&s, "2026-10-23", "fri", 1);
        finalize(&s, fri, 5).unwrap();
        let r = yesterday_ref(&s, d("2026-10-26")).unwrap().unwrap();
        assert_eq!(r.id, fri);
        assert_eq!(r.draft, draft("fri"));
        assert!(yesterday_ref(&s, d("2026-10-23")).unwrap().is_none());
    }

    #[test]
    fn yesterday_ref_ignores_unfinalized_and_future() {
        let s = Store::open_in_memory().unwrap();
        add(&s, "2026-10-22", "unfinal", 1);
        let later = add(&s, "2026-10-28", "future", 2);
        finalize(&s, later, 5).unwrap();
        assert!(yesterday_ref(&s, d("2026-10-26")).unwrap().is_none());
    }

    #[test]
    fn unfinalize_after_two_finalizes_falls_back_to_previous_day() {
        let s = Store::open_in_memory().unwrap();
        let prev = add(&s, "2026-10-21", "prev", 1);
        finalize(&s, prev, 5).unwrap();
        let a = add(&s, "2026-10-22", "a", 2);
        let b = add(&s, "2026-10-22", "b", 3);
        finalize(&s, a, 10).unwrap();
        finalize(&s, b, 11).unwrap();
        assert_eq!(yesterday_ref(&s, d("2026-10-23")).unwrap().unwrap().id, b);
        assert_eq!(unfinalize(&s, d("2026-10-22")).unwrap(), 1); // only one row is ever finalized
        assert!(finalized_ids(&s, "2026-10-22").is_empty());
        assert_eq!(
            yesterday_ref(&s, d("2026-10-23")).unwrap().unwrap().id,
            prev
        );
    }

    #[test]
    fn unfinalize_clears_two_finalized_rows_of_a_day() {
        let s = Store::open_in_memory().unwrap();
        let a = add(&s, "2026-10-22", "a", 100);
        let b = add(&s, "2026-10-22", "b", 200);
        assert!(set_finalized_at_unchecked(&s, a, 300).unwrap());
        assert!(set_finalized_at_unchecked(&s, b, 400).unwrap());
        assert!(!set_finalized_at_unchecked(&s, 99, 1).unwrap());
        assert_eq!(finalized_ids(&s, "2026-10-22"), vec![a, b]);
        assert_eq!(unfinalize(&s, d("2026-10-22")).unwrap(), 2);
        assert!(finalized_ids(&s, "2026-10-22").is_empty());
    }

    #[test]
    fn unfinalize_empty_day_is_zero_and_other_days_untouched() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(unfinalize(&s, d("2026-10-22")).unwrap(), 0);
        let a = add(&s, "2026-10-21", "a", 1);
        finalize(&s, a, 5).unwrap();
        assert_eq!(unfinalize(&s, d("2026-10-22")).unwrap(), 0);
        assert_eq!(finalized_ids(&s, "2026-10-21"), vec![a]);
    }

    fn items(texts: &[&str]) -> Vec<EodItem> {
        texts
            .iter()
            .map(|t| EodItem {
                text: (*t).into(),
                project_id: None,
            })
            .collect()
    }

    #[test]
    fn reference_text_keeps_the_labelled_single_line_format() {
        let d = EodDraft {
            done: items(&["Alpha Gadget", "Beta Widget"]),
            in_progress: items(&["River Fossil"]),
            up_next: items(&["Lemon Lamp"]),
        };
        assert_eq!(
            reference_text(&d),
            "Done: Alpha Gadget, Beta Widget; In progress: River Fossil; Up next: Lemon Lamp"
        );
    }

    #[test]
    fn reference_text_writes_nothing_for_empty_sections() {
        let d = EodDraft {
            in_progress: items(&["Only this"]),
            ..Default::default()
        };
        assert_eq!(
            reference_text(&d),
            "Done: nothing; In progress: Only this; Up next: nothing"
        );
        assert_eq!(
            reference_text(&EodDraft::default()),
            "Done: nothing; In progress: nothing; Up next: nothing"
        );
    }

    #[test]
    fn reference_text_neutralises_separators_inside_titles() {
        let d = EodDraft {
            done: items(&["Fix a, b ; c"]),
            in_progress: items(&["Review x;y", "Plan p, q"]),
            up_next: items(&["Ship,  it"]),
        };
        assert_eq!(
            reference_text(&d),
            "Done: Fix a - b - c; In progress: Review x -y, Plan p - q; Up next: Ship - it"
        );
    }

    #[test]
    fn reference_text_round_trips_through_pending_titles() {
        let d = EodDraft {
            done: items(&["Done one", "Done two"]),
            in_progress: items(&["River Fossil, Spinach", "Horizon; work"]),
            up_next: items(&["Lemon Lamp Cucumber"]),
        };
        assert_eq!(
            pending_titles(&reference_text(&d)),
            vec![
                "River Fossil - Spinach",
                "Horizon - work",
                "Lemon Lamp Cucumber"
            ]
        );
        let none_next = EodDraft {
            in_progress: items(&["Only this"]),
            ..Default::default()
        };
        assert_eq!(
            pending_titles(&reference_text(&none_next)),
            vec!["Only this"]
        );
        assert!(pending_titles(&reference_text(&EodDraft::default())).is_empty());
    }

    #[test]
    fn pending_titles_strip_labels_and_skip_done() {
        let r = "Done: Alpha Gadget; In progress: River Fossil Spinach Horizon; Up next: Lemon Lamp Cucumber";
        assert_eq!(
            pending_titles(r),
            vec!["River Fossil Spinach Horizon", "Lemon Lamp Cucumber"]
        );
    }

    #[test]
    fn update_content_keeps_the_finalized_mark() {
        let s = Store::open_in_memory().unwrap();
        let a = add(&s, "2026-10-22", "a", 1);
        finalize(&s, a, 50).unwrap();
        let edited = EodDraft {
            up_next: items(&["Edited by hand"]),
            ..draft("a, reworded")
        };
        assert!(update_content(&s, a, &edited).unwrap());
        let l = latest_draft(&s, d("2026-10-22")).unwrap().unwrap();
        assert_eq!(l.id, a);
        assert_eq!(l.draft, edited);
        assert_eq!(l.finalized_at_ms, Some(50), "the finalized mark stays");
        assert_eq!(l.created_at_ms, 1);
        assert_eq!(l.model.as_deref(), Some("m"));
        assert_eq!(l.yesterday_ref.as_deref(), Some("ref"));
        assert!(!update_content(&s, 9999, &edited).unwrap(), "unknown id");
    }

    #[test]
    fn override_wins_then_the_finalized_ref() {
        let s = Store::open_in_memory().unwrap();
        let today = d("2026-10-26");
        assert_eq!(effective_yesterday_ref(&s, today).unwrap(), None);
        let fri = add(&s, "2026-10-23", "fri", 1);
        finalize(&s, fri, 7).unwrap();
        let finalized = (
            reference_text(&draft("fri")),
            RefSource::Finalized {
                draft_id: fri,
                finalized_at_ms: 7,
            },
        );
        assert_eq!(
            effective_yesterday_ref(&s, today).unwrap(),
            Some(finalized.clone())
        );

        set_yesterday_override(&s, today, "Done: edited by hand").unwrap();
        assert_eq!(
            effective_yesterday_ref(&s, today).unwrap(),
            Some(("Done: edited by hand".to_string(), RefSource::Override))
        );
        assert_eq!(
            crate::settings::get_text(&s, "yesterday_ref_override/2026-10-26")
                .unwrap()
                .as_deref(),
            Some("Done: edited by hand"),
            "stored under the day's key"
        );
        assert_eq!(
            yesterday_override(&s, today).unwrap().as_deref(),
            Some("Done: edited by hand")
        );
        // The override belongs to its day only.
        assert_eq!(
            effective_yesterday_ref(&s, d("2026-10-27")).unwrap(),
            Some(finalized.clone())
        );

        assert!(clear_yesterday_override(&s, today).unwrap());
        assert!(!clear_yesterday_override(&s, today).unwrap());
        assert_eq!(effective_yesterday_ref(&s, today).unwrap(), Some(finalized));
    }

    #[test]
    fn blank_override_clears() {
        let s = Store::open_in_memory().unwrap();
        let today = d("2026-10-26");
        set_yesterday_override(&s, today, "Done: x").unwrap();
        set_yesterday_override(&s, today, " \n\t ").unwrap();
        assert_eq!(yesterday_override(&s, today).unwrap(), None);
        assert_eq!(effective_yesterday_ref(&s, today).unwrap(), None);
        assert_eq!(
            crate::settings::get_text(&s, "yesterday_ref_override/2026-10-26").unwrap(),
            None,
            "no blank row left behind"
        );
        set_yesterday_override(&s, today, "").unwrap();
        assert_eq!(yesterday_override(&s, today).unwrap(), None);

        // One rule for both readers: a blank override is unset.
        let fri = add(&s, "2026-10-23", "fri", 1);
        finalize(&s, fri, 7).unwrap();
        let finalized = Some((
            reference_text(&draft("fri")),
            RefSource::Finalized {
                draft_id: fri,
                finalized_at_ms: 7,
            },
        ));
        crate::settings::set_text(&s, "yesterday_ref_override/2026-10-26", "  ").unwrap();
        assert_eq!(yesterday_override(&s, today).unwrap(), None);
        assert_eq!(effective_yesterday_ref(&s, today).unwrap(), finalized);
        assert_eq!(
            resolve_yesterday_ref(&s, today, Some(" \n ")).unwrap(),
            finalized
        );
        assert_eq!(resolve_yesterday_ref(&s, today, None).unwrap(), finalized);
        assert_eq!(
            resolve_yesterday_ref(&s, today, Some("Done: given")).unwrap(),
            Some(("Done: given".to_string(), RefSource::Override))
        );
    }

    #[test]
    fn corrupt_content_is_an_error() {
        let s = Store::open_in_memory().unwrap();
        s.conn()
            .execute(
                "INSERT INTO eod_drafts(day, created_at, content) VALUES ('2026-10-22', 1, 'not json')",
                [],
            )
            .unwrap();
        assert!(matches!(
            latest_draft(&s, d("2026-10-22")),
            Err(StoreError::Corrupt(_))
        ));
    }
}
