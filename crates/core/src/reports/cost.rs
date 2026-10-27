//! LLM cost totals for the header's cost pill (`$ / tokens`).

use crate::store::{Store, StoreError};
use crate::time::Millis;

/// Spend over a time range. `unknown_cost_calls` counts successful calls the
/// provider gave no price for, so the pill can say the dollars are a floor.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CostTotal {
    pub usd: f64,
    pub tokens: i64,
    pub calls: usize,
    pub unknown_cost_calls: usize,
}

/// Sums `llm_calls` with `created_at` in `[from_ms, to_ms)`: every call,
/// `key_info` included (what the spending cap counts).
pub fn total(store: &Store, from_ms: Millis, to_ms: Millis) -> Result<CostTotal, StoreError> {
    sum(store, from_ms, to_ms, "1")
}

/// [`total`] over the pass-1 and pass-2 calls only: the requests and tokens
/// the Costs view reports, which leave out the `key_info` checks exactly as
/// [`cost_rows`] does.
pub fn report_total(
    store: &Store,
    from_ms: Millis,
    to_ms: Millis,
) -> Result<CostTotal, StoreError> {
    sum(store, from_ms, to_ms, "kind IN ('pass1', 'pass2')")
}

/// `filter` is a fixed SQL condition, never user input.
fn sum(
    store: &Store,
    from_ms: Millis,
    to_ms: Millis,
    filter: &'static str,
) -> Result<CostTotal, StoreError> {
    Ok(store.conn().query_row(
        &format!(
            "SELECT COALESCE(SUM(cost_usd), 0.0),
                    COALESCE(SUM(prompt_tokens + completion_tokens), 0),
                    COUNT(*),
                    COALESCE(SUM(status = 'ok' AND cost_usd IS NULL), 0)
             FROM llm_calls WHERE created_at >= ?1 AND created_at < ?2 AND {filter}"
        ),
        [from_ms, to_ms],
        |r| {
            Ok(CostTotal {
                usd: r.get(0)?,
                tokens: r.get(1)?,
                calls: r.get::<_, i64>(2)? as usize,
                unknown_cost_calls: r.get::<_, i64>(3)? as usize,
            })
        },
    )?)
}

/// What a [`CostRow`] stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostRowKind {
    /// Pass-1 calls of one recording session.
    Session,
    /// Pass-2 calls of one draft, or one call whose result was dropped.
    Summary,
}

/// Spend of one recording session or one summary. `id` is the session or
/// draft id; a call without either (its batch or draft is gone, or its
/// result was dropped by a late cancel) is a row of its own with
/// `id = -llm_calls.id`, so the rows always add up to [`total`].
#[derive(Debug, Clone, PartialEq)]
pub struct CostRow {
    pub kind: CostRowKind,
    pub id: i64,
    pub started_at_ms: Millis,
    pub ended_at_ms: Option<Millis>,
    pub calls: usize,
    pub usd: f64,
    pub unknown_cost_calls: usize,
}

/// The pass-1 and pass-2 calls with `created_at` in `[from_ms, to_ms)`,
/// grouped by session (pass 1, by the batch's session) and by draft (pass 2,
/// started at the draft's creation), newest first. `key_info` calls are not
/// listed. Calls with no session or draft each get their own row.
pub fn cost_rows(
    store: &Store,
    from_ms: Millis,
    to_ms: Millis,
) -> Result<Vec<CostRow>, StoreError> {
    let mut stmt = store.conn().prepare(
        "SELECT c.id, c.kind, c.cost_usd, c.status, c.created_at,
                s.id, s.started_at, s.ended_at, d.id, d.created_at
         FROM llm_calls c
         LEFT JOIN batches b ON b.id = c.batch_id
         LEFT JOIN sessions s ON s.id = b.session_id
         LEFT JOIN eod_drafts d ON d.id = c.draft_id
         WHERE c.kind IN ('pass1', 'pass2') AND c.created_at >= ?1 AND c.created_at < ?2
         ORDER BY c.created_at, c.id",
    )?;
    let mut rows: Vec<CostRow> = Vec::new();
    let mut index: std::collections::HashMap<(bool, i64), usize> = std::collections::HashMap::new();
    let mut found = stmt.query([from_ms, to_ms])?;
    while let Some(r) = found.next()? {
        let call_id: i64 = r.get(0)?;
        let summary = r.get::<_, String>(1)? == "pass2";
        let cost: Option<f64> = r.get(2)?;
        let unknown = r.get::<_, String>(3)? == "ok" && cost.is_none();
        let at: Millis = r.get(4)?;
        let (group, started, ended) = if summary {
            match r.get::<_, Option<i64>>(8)? {
                Some(d) => (d, r.get::<_, Millis>(9)?, None),
                None => (-call_id, at, None),
            }
        } else {
            match r.get::<_, Option<i64>>(5)? {
                Some(s) => (s, r.get::<_, Millis>(6)?, r.get::<_, Option<Millis>>(7)?),
                None => (-call_id, at, None),
            }
        };
        let slot = *index.entry((summary, group)).or_insert_with(|| {
            rows.push(CostRow {
                kind: if summary {
                    CostRowKind::Summary
                } else {
                    CostRowKind::Session
                },
                id: group,
                started_at_ms: started,
                ended_at_ms: ended,
                calls: 0,
                usd: 0.0,
                unknown_cost_calls: 0,
            });
            rows.len() - 1
        });
        let row = &mut rows[slot];
        row.calls += 1;
        row.usd += cost.unwrap_or(0.0);
        row.unknown_cost_calls += usize::from(unknown);
    }
    rows.sort_by(|a, b| b.started_at_ms.cmp(&a.started_at_ms).then(b.id.cmp(&a.id)));
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(store: &Store, kind: &str, p: i64, c: i64, cost: Option<f64>, status: &str, at: i64) {
        store
            .conn()
            .execute(
                "INSERT INTO llm_calls(kind, model, prompt_tokens, completion_tokens, cost_usd, status, created_at)
                 VALUES (?1, 'm', ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![kind, p, c, cost, status, at],
            )
            .unwrap();
    }

    #[test]
    fn cost_total_sums_known_and_counts_unknown() {
        let store = Store::open_in_memory().unwrap();
        call(&store, "pass1", 100, 20, Some(0.25), "ok", 1_000);
        call(&store, "pass2", 50, 5, None, "ok", 1_500);
        call(&store, "pass1", 10, 0, Some(0.5), "error", 1_999);
        call(&store, "pass1", 999, 999, Some(9.0), "ok", 2_000); // at `to`: out
        call(&store, "pass1", 999, 999, Some(9.0), "ok", 999); // before `from`
        let t = total(&store, 1_000, 2_000).unwrap();
        assert_eq!(t.calls, 3);
        assert_eq!(t.tokens, 185);
        assert!((t.usd - 0.75).abs() < 1e-9, "{}", t.usd);
        assert_eq!(t.unknown_cost_calls, 1);
        assert_eq!(total(&store, 5_000, 6_000).unwrap(), CostTotal::default());
    }

    #[test]
    fn report_total_leaves_out_key_info_calls() {
        let store = Store::open_in_memory().unwrap();
        call(&store, "pass1", 100, 20, Some(0.25), "ok", 1_000);
        call(&store, "pass2", 50, 5, None, "ok", 1_500);
        call(&store, "key_info", 7, 3, Some(0.01), "ok", 1_600);
        let r = report_total(&store, 1_000, 2_000).unwrap();
        assert_eq!((r.calls, r.tokens, r.unknown_cost_calls), (2, 175, 1));
        assert!((r.usd - 0.25).abs() < 1e-9, "{}", r.usd);
        // The cap's total keeps it.
        let t = total(&store, 1_000, 2_000).unwrap();
        assert_eq!((t.calls, t.tokens), (3, 185));
    }

    #[test]
    fn cost_rows_group_by_session_and_draft_and_skip_key_info() {
        let store = Store::open_in_memory().unwrap();
        let c = store.conn();
        c.execute_batch(
            "INSERT INTO sessions(id, started_at, ended_at, state) VALUES (1, 1000, 9000, 'idle'), (2, 20000, NULL, 'recording');
             INSERT INTO batches(id, session_id, state, opened_at) VALUES (10, 1, 'done', 1100), (11, 1, 'done', 1200), (12, 2, 'done', 20100);
             INSERT INTO eod_drafts(id, day, created_at, content) VALUES (5, '2027-01-15', 9500, '{}');",
        )
        .unwrap();
        let add = |kind: &str,
                   batch: Option<i64>,
                   draft: Option<i64>,
                   cost: Option<f64>,
                   status: &str,
                   at: i64| {
            c.execute(
                "INSERT INTO llm_calls(kind, batch_id, draft_id, model, prompt_tokens, completion_tokens, cost_usd, status, created_at)
                 VALUES (?1, ?2, ?3, 'm', 10, 1, ?4, ?5, ?6)",
                rusqlite::params![kind, batch, draft, cost, status, at],
            )
            .unwrap();
        };
        add("pass1", Some(10), None, Some(0.25), "ok", 1_150);
        add("pass1", Some(11), None, Some(0.25), "ok", 1_250);
        add("pass1", Some(12), None, None, "ok", 20_150); // unknown cost
        add("pass2", None, Some(5), Some(1.0), "ok", 9_600);
        add("pass2", None, None, Some(0.5), "ok", 9_700); // dropped result: no draft
        add("key_info", None, None, Some(0.0), "ok", 9_800); // not a row
        let rows = cost_rows(&store, 0, 100_000).unwrap();
        // Newest first: session 2, the orphan summary, draft 5, session 1.
        let shape: Vec<_> = rows
            .iter()
            .map(|r| (r.kind, r.started_at_ms, r.calls))
            .collect();
        assert_eq!(
            shape,
            [
                (CostRowKind::Session, 20_000, 1),
                (CostRowKind::Summary, 9_700, 1),
                (CostRowKind::Summary, 9_500, 1),
                (CostRowKind::Session, 1_000, 2),
            ]
        );
        assert_eq!(rows[0].id, 2);
        assert_eq!(rows[0].unknown_cost_calls, 1);
        assert_eq!(rows[0].ended_at_ms, None);
        assert_eq!(rows[3].ended_at_ms, Some(9_000));
        assert!((rows[3].usd - 0.5).abs() < 1e-9);
        assert_eq!(rows[2].id, 5);
        // The rows add up to the total over the same range, minus key_info.
        let t = total(&store, 0, 100_000).unwrap();
        assert_eq!(rows.iter().map(|r| r.calls).sum::<usize>() + 1, t.calls);
        assert!((rows.iter().map(|r| r.usd).sum::<f64>() - t.usd).abs() < 1e-9);
    }
}
