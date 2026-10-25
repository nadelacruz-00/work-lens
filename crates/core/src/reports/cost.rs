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

/// Sums `llm_calls` with `created_at` in `[from_ms, to_ms)`.
pub fn total(store: &Store, from_ms: Millis, to_ms: Millis) -> Result<CostTotal, StoreError> {
    Ok(store.conn().query_row(
        "SELECT COALESCE(SUM(cost_usd), 0.0),
                COALESCE(SUM(prompt_tokens + completion_tokens), 0),
                COUNT(*),
                COALESCE(SUM(status = 'ok' AND cost_usd IS NULL), 0)
         FROM llm_calls WHERE created_at >= ?1 AND created_at < ?2",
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
}
