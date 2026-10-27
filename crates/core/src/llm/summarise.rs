//! Pass-1 orchestration: one batch in, a timeline out, with the retry policy
//! from the spec's rescue map and one `llm_calls` row per attempt. The retry
//! loop ([`complete_with_retries`]) is request-agnostic and shared with pass 2.

#[cfg(any(test, feature = "test-util"))]
use std::sync::{Mutex, PoisonError};

use super::client::LlmClient;
use super::error::LlmError;
use super::parse::parse_summary;
use super::pass1_prompt::{BatchContext, Pass1Frame, build_pass1};
use super::timeline::{BatchFrame, TimelineEntry, build};
use super::types::{LlmCompletion, LlmRequest, LlmUsage};
use crate::BoxFuture;
use crate::store::{Store, StoreError};
use crate::time::{Clock, Millis};

/// Suffix appended to the user text when re-asking after invalid JSON.
const JSON_ONLY_SUFFIX: &str = "\n\nReply with JSON only.";

/// Sleeps between retry attempts; abstracted so tests never wait.
pub trait Sleeper: Send + Sync {
    fn sleep_ms(&self, ms: u64) -> BoxFuture<'_, ()>;
}

/// Real sleeper backed by `tokio::time::sleep`.
#[cfg(feature = "tokio")]
#[derive(Debug, Clone, Copy, Default)]
pub struct TokioSleeper;

#[cfg(feature = "tokio")]
impl Sleeper for TokioSleeper {
    fn sleep_ms(&self, ms: u64) -> BoxFuture<'_, ()> {
        Box::pin(tokio::time::sleep(std::time::Duration::from_millis(ms)))
    }
}

/// Records requested delays without sleeping.
#[cfg(any(test, feature = "test-util"))]
#[derive(Debug, Default)]
pub struct RecordingSleeper {
    delays: Mutex<Vec<u64>>,
}

#[cfg(any(test, feature = "test-util"))]
impl RecordingSleeper {
    pub fn new() -> Self {
        Self::default()
    }

    /// Delays requested so far, in order.
    pub fn delays(&self) -> Vec<u64> {
        self.delays
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(any(test, feature = "test-util"))]
impl Sleeper for RecordingSleeper {
    fn sleep_ms(&self, ms: u64) -> BoxFuture<'_, ()> {
        self.delays
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(ms);
        Box::pin(std::future::ready(()))
    }
}

/// Retry delays for transport-level failures (V1: 1.5 s, 4 s, 9 s).
///
/// With `max_attempts = 3` only the first two delays are used (one before
/// attempt 2, one before attempt 3); the third entry is V1's array kept verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    pub delays_ms: Vec<u64>,
    pub max_attempts: u32,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            delays_ms: vec![1500, 4000, 9000],
            max_attempts: 3,
        }
    }
}

#[derive(Clone)]
pub struct BatchInput {
    pub batch_id: i64,
    pub frames: Vec<Pass1Frame>,
    pub context: BatchContext,
    pub batch_end_ms: Millis,
    pub model: String,
    pub fallback_models: Vec<String>,
    pub never_include: Vec<String>,
}

/// Written out field by field so a future byte-carrying field cannot leak
/// into logs through a derive; frames print `jpeg_len`, not their bytes.
impl std::fmt::Debug for BatchInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchInput")
            .field("batch_id", &self.batch_id)
            .field("frames", &self.frames)
            .field("context", &self.context)
            .field("batch_end_ms", &self.batch_end_ms)
            .field("model", &self.model)
            .field("fallback_models", &self.fallback_models)
            .field("never_include", &self.never_include)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BatchOutcome {
    pub entries: Vec<TimelineEntry>,
    pub overview: Option<String>,
    pub model: String,
    pub usage: LlmUsage,
}

#[derive(Debug, thiserror::Error)]
pub enum BatchFailure {
    /// Unauthorized / out of credits: stop the session's summarising.
    #[error("summarising stopped: {0}")]
    Stopped(LlmError),
    /// Retries exhausted on a transient error: the caller spills the frames.
    #[error("batch failed: {0}")]
    Failed(LlmError),
    /// Deterministic failure: retrying the same batch will not help.
    #[error("batch failed permanently: {0}")]
    Permanent(LlmError),
}

impl BatchFailure {
    /// The error of the last attempt.
    pub fn into_error(self) -> LlmError {
        match self {
            Self::Stopped(e) | Self::Failed(e) | Self::Permanent(e) => e,
        }
    }
}

fn call_record(
    clock: &dyn Clock,
    kind: CallKind,
    batch_id: Option<i64>,
    model: &str,
    usage: &LlmUsage,
    status: &'static str,
) -> LlmCallRecord {
    LlmCallRecord {
        kind,
        batch_id,
        draft_id: None,
        model: model.to_string(),
        prompt_tokens: usage.prompt_tokens,
        completion_tokens: usage.completion_tokens,
        cost_usd: usage.cost_usd,
        status,
        created_at: clock.now_ms(),
    }
}

fn status_name(err: &LlmError) -> &'static str {
    match err {
        LlmError::Timeout => "timeout",
        LlmError::Server(_) => "server",
        LlmError::RateLimited => "rate_limited",
        LlmError::Unauthorized => "unauthorized",
        LlmError::NoCredits => "no_credits",
        LlmError::ModelUnavailable => "model_unavailable",
        LlmError::BadJson(_) => "bad_json",
        LlmError::Refusal => "refusal",
        LlmError::Empty => "empty",
        LlmError::BadIndices => "bad_indices",
        LlmError::EmptyFrame(_) => "empty_frame",
        LlmError::Network(_) => "network",
        LlmError::Rejected(_) => "rejected",
    }
}

/// What an `llm_calls` row was spent on (the schema's `kind` CHECK values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallKind {
    Pass1,
    Pass2,
    KeyInfo,
}

impl CallKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass1 => "pass1",
            Self::Pass2 => "pass2",
            Self::KeyInfo => "key_info",
        }
    }
}

/// One attempt's audit record; persisted by [`record_calls`].
#[derive(Debug, Clone, PartialEq)]
pub struct LlmCallRecord {
    pub kind: CallKind,
    /// The pass-1 batch; `None` for pass 2 and key-info calls.
    pub batch_id: Option<i64>,
    /// The pass-2 draft; known only after `insert_draft`, see [`Self::with_draft_id`].
    pub draft_id: Option<i64>,
    pub model: String,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cost_usd: Option<f64>,
    pub status: &'static str,
    pub created_at: Millis,
}

impl LlmCallRecord {
    /// The record attributed to draft `id` (set once the draft is inserted).
    pub fn with_draft_id(mut self, id: i64) -> Self {
        self.draft_id = Some(id);
        self
    }
}

/// Outcome of [`summarise_batch`]; `calls` is returned on success and failure.
#[derive(Debug)]
pub struct SummariseReport {
    pub result: Result<BatchOutcome, BatchFailure>,
    pub calls: Vec<LlmCallRecord>,
}

/// Persist call records as `llm_calls` rows in one transaction.
pub fn record_calls(store: &Store, calls: &[LlmCallRecord]) -> Result<(), StoreError> {
    let tx = store.conn().unchecked_transaction()?;
    for c in calls {
        tx.execute(
            "INSERT INTO llm_calls(kind, batch_id, draft_id, model, prompt_tokens, completion_tokens, cost_usd, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                c.kind.as_str(),
                c.batch_id,
                c.draft_id,
                c.model,
                c.prompt_tokens,
                c.completion_tokens,
                c.cost_usd,
                c.status,
                c.created_at
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Summarise one batch (pass 1) with the rescue-map retry policy.
///
/// Transport errors (timeout, 5xx, 429, network) are retried up to
/// `policy.max_attempts` attempts in total, sleeping `delays_ms[n-1]` before
/// attempt `n+1`. Invalid JSON gets one re-ask in JSON mode, an empty or
/// refused reply one plain retry; none of those sleep. Every attempt writes one
/// `llm_calls` row. A frame with no JPEG data fails the batch as
/// `Permanent(EmptyFrame)` before any call.
pub async fn summarise_batch(
    client: &dyn LlmClient,
    clock: &dyn Clock,
    sleeper: &dyn Sleeper,
    input: &BatchInput,
    policy: &RetryPolicy,
) -> SummariseReport {
    let started = std::time::Instant::now();
    let mut calls = Vec::new();
    let result = run_attempts(client, clock, sleeper, input, policy, &mut calls).await;
    crate::telemetry::log_elapsed_ok(crate::telemetry::SPAN_BATCH_SEND, started, result.is_ok());
    SummariseReport { result, calls }
}

async fn run_attempts(
    client: &dyn LlmClient,
    clock: &dyn Clock,
    sleeper: &dyn Sleeper,
    input: &BatchInput,
    policy: &RetryPolicy,
    calls: &mut Vec<LlmCallRecord>,
) -> Result<BatchOutcome, BatchFailure> {
    // An empty frame would desynchronise the images from the annotated frame
    // list (or be rejected by the API); refuse the batch before any call.
    if let Some(f) = input.frames.iter().find(|f| f.jpeg.is_empty()) {
        return Err(BatchFailure::Permanent(LlmError::EmptyFrame(f.index)));
    }
    let (system_prompt, user_text, images) =
        build_pass1(&input.frames, &input.context, &input.never_include);
    let batch_frames: Vec<BatchFrame> = input
        .frames
        .iter()
        .map(|f| BatchFrame {
            index: f.index,
            captured_at_ms: f.captured_at_ms,
            app: (!f.app.is_empty()).then(|| f.app.clone()),
        })
        .collect();
    let req = LlmRequest {
        model: input.model.clone(),
        fallback_models: input.fallback_models.clone(),
        system_prompt,
        user_text,
        images,
        json_mode: false,
    };
    let env = Retrying {
        client,
        clock,
        sleeper,
        policy,
    };
    let call = CallTarget {
        kind: CallKind::Pass1,
        batch_id: Some(input.batch_id),
    };
    let accept = |done: &LlmCompletion| match parse_summary(Some(&done.content)) {
        Ok(summary) if !summary.tasks.is_empty() => Ok(summary),
        Ok(_) => Err(LlmError::Empty),
        Err(e) => Err(e),
    };
    let (summary, done) = complete_with_retries(&env, req, call, accept, calls).await?;
    Ok(BatchOutcome {
        entries: build(&summary, &batch_frames, input.batch_end_ms),
        overview: summary.overview,
        model: done.model,
        usage: done.usage,
    })
}

/// The collaborators of [`complete_with_retries`].
pub(crate) struct Retrying<'a> {
    pub client: &'a dyn LlmClient,
    pub clock: &'a dyn Clock,
    pub sleeper: &'a dyn Sleeper,
    pub policy: &'a RetryPolicy,
}

/// What the call records of [`complete_with_retries`] are attributed to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallTarget {
    pub kind: CallKind,
    pub batch_id: Option<i64>,
}

/// Sends `req` with the rescue-map retry policy, pushing one record per
/// attempt to `calls`. `accept` turns a completion into the caller's value or
/// an error (`BadJson`, `Empty`, ...), which drives the same rescues as a
/// transport error:
///
/// - Unauthorized / NoCredits: stop ([`BatchFailure::Stopped`]).
/// - BadJson: one re-ask in JSON mode with "Reply with JSON only." appended.
/// - Refusal / Empty: one plain retry, then [`BatchFailure::Permanent`].
/// - Timeout, 5xx, 429, network: up to `policy.max_attempts` attempts in
///   total, sleeping `delays_ms[n-1]` before attempt `n+1`.
/// - Anything else: [`BatchFailure::Permanent`] without a retry.
pub(crate) async fn complete_with_retries<T, F>(
    env: &Retrying<'_>,
    mut req: LlmRequest,
    call: CallTarget,
    mut accept: F,
    calls: &mut Vec<LlmCallRecord>,
) -> Result<(T, LlmCompletion), BatchFailure>
where
    F: FnMut(&LlmCompletion) -> Result<T, LlmError>,
{
    let record = |model: &str, usage: &LlmUsage, status: &'static str| {
        call_record(env.clock, call.kind, call.batch_id, model, usage, status)
    };
    let mut transport_failures = 0u32;
    let mut json_reasked = false;
    let mut empty_retried = false;

    loop {
        let err = match env.client.complete(&req).await {
            Ok(done) => match accept(&done) {
                Ok(value) => {
                    calls.push(record(&done.model, &done.usage, "ok"));
                    return Ok((value, done));
                }
                Err(e) => {
                    calls.push(record(&done.model, &done.usage, status_name(&e)));
                    e
                }
            },
            Err(e) => {
                calls.push(record(&req.model, &LlmUsage::default(), status_name(&e)));
                e
            }
        };

        match err {
            LlmError::Unauthorized | LlmError::NoCredits => return Err(BatchFailure::Stopped(err)),
            LlmError::BadJson(_) => {
                if json_reasked {
                    return Err(BatchFailure::Failed(err));
                }
                json_reasked = true;
                req.json_mode = true;
                if !req.user_text.ends_with(JSON_ONLY_SUFFIX) {
                    req.user_text.push_str(JSON_ONLY_SUFFIX);
                }
            }
            LlmError::Refusal | LlmError::Empty => {
                if empty_retried {
                    return Err(BatchFailure::Permanent(err));
                }
                empty_retried = true;
            }
            _ if err.is_retryable() => {
                transport_failures += 1;
                if transport_failures >= env.policy.max_attempts {
                    return Err(BatchFailure::Failed(err));
                }
                // Past the end of the table, keep using the last delay.
                let idx = (transport_failures as usize - 1)
                    .min(env.policy.delays_ms.len().saturating_sub(1));
                if let Some(ms) = env.policy.delays_ms.get(idx) {
                    env.sleeper.sleep_ms(*ms).await;
                }
            }
            // ModelUnavailable (fallbacks already in the request), Rejected, BadIndices.
            _ => return Err(BatchFailure::Permanent(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::fake::FakeLlmClient;
    use crate::llm::types::LlmCompletion;
    use crate::time::FakeClock;

    const GOOD: &str = r#"{"overview":"Did things","tasks":[{"title":"Write code","category":"Development","fromFrame":0,"toFrame":1,"confidence":0.9}]}"#;

    fn completion(content: &str, cost: Option<f64>) -> LlmCompletion {
        LlmCompletion {
            content: content.into(),
            model: "m-used".into(),
            usage: LlmUsage {
                prompt_tokens: 100,
                completion_tokens: 20,
                total_tokens: 120,
                cost_usd: cost,
            },
        }
    }

    fn store() -> Store {
        let s = Store::open_in_memory().unwrap();
        s.conn()
            .execute_batch(
                "INSERT INTO sessions(id, started_at, state) VALUES (1, 0, 'recording');
                 INSERT INTO batches(id, session_id, state, opened_at) VALUES (7, 1, 'sending', 0);",
            )
            .unwrap();
        s
    }

    fn input() -> BatchInput {
        let frame = |i: u32| Pass1Frame {
            index: i,
            captured_at_ms: 1_000_000 + i64::from(i) * 60_000,
            jpeg: vec![1, 2, 3],
            app: if i == 0 { "code".into() } else { String::new() },
            window: "w".into(),
        };
        BatchInput {
            batch_id: 7,
            frames: vec![frame(0), frame(1)],
            context: BatchContext {
                batch_number: 1,
                session_start_ms: 900_000,
                previous_titles: vec![],
            },
            batch_end_ms: 1_120_000,
            model: "m-main".into(),
            fallback_models: vec!["m-fb".into()],
            never_include: vec![],
        }
    }

    struct Run {
        result: Result<BatchOutcome, BatchFailure>,
        calls: Vec<LlmCallRecord>,
        client: FakeLlmClient,
        sleeper: RecordingSleeper,
        store: Store,
    }

    async fn run(script: Vec<Result<LlmCompletion, LlmError>>) -> Run {
        let client = FakeLlmClient::new();
        for r in script {
            client.push_complete(r);
        }
        let sleeper = RecordingSleeper::new();
        let store = store();
        let clock = FakeClock::new(5_000);
        let report =
            summarise_batch(&client, &clock, &sleeper, &input(), &RetryPolicy::default()).await;
        record_calls(&store, &report.calls).unwrap();
        Run {
            result: report.result,
            calls: report.calls,
            client,
            sleeper,
            store,
        }
    }

    type Row = (String, Option<String>, i64, i64, Option<f64>, String, i64);

    fn rows(store: &Store) -> Vec<Row> {
        let mut stmt = store
            .conn()
            .prepare(
                "SELECT kind, model, prompt_tokens, completion_tokens, cost_usd, status, created_at
                 FROM llm_calls WHERE batch_id = 7 ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    fn statuses(store: &Store) -> Vec<String> {
        rows(store).into_iter().map(|r| r.5).collect()
    }

    #[tokio::test]
    async fn happy_path_builds_timeline_and_records_one_call() {
        let r = run(vec![Ok(completion(GOOD, Some(0.002)))]).await;
        let out = r.result.unwrap();
        assert_eq!(out.entries.len(), 1);
        assert_eq!(out.entries[0].title, "Write code");
        assert_eq!(out.overview.as_deref(), Some("Did things"));
        assert_eq!(out.model, "m-used");
        assert_eq!(out.usage.total_tokens, 120);
        let reqs = r.client.requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].model, "m-main");
        assert_eq!(reqs[0].fallback_models, vec!["m-fb".to_string()]);
        assert_eq!(reqs[0].images.len(), 2);
        assert!(r.sleeper.delays().is_empty());
        let rows = rows(&r.store);
        assert_eq!(
            rows,
            vec![(
                "pass1".into(),
                Some("m-used".into()),
                100,
                20,
                Some(0.002),
                "ok".into(),
                5_000
            )]
        );
    }

    #[tokio::test]
    async fn unauthorized_stops_after_one_call() {
        let r = run(vec![
            Err(LlmError::Unauthorized),
            Ok(completion(GOOD, None)),
        ])
        .await;
        assert!(matches!(
            r.result,
            Err(BatchFailure::Stopped(LlmError::Unauthorized))
        ));
        assert_eq!(r.client.requests().len(), 1);
        assert_eq!(statuses(&r.store), vec!["unauthorized"]);
    }

    #[tokio::test]
    async fn no_credits_stops() {
        let r = run(vec![Err(LlmError::NoCredits)]).await;
        assert!(matches!(
            r.result,
            Err(BatchFailure::Stopped(LlmError::NoCredits))
        ));
        assert_eq!(statuses(&r.store), vec!["no_credits"]);
    }

    #[tokio::test]
    async fn rate_limited_twice_then_ok_sleeps_per_policy() {
        let r = run(vec![
            Err(LlmError::RateLimited),
            Err(LlmError::RateLimited),
            Ok(completion(GOOD, None)),
        ])
        .await;
        assert!(r.result.is_ok());
        assert_eq!(r.sleeper.delays(), vec![1500, 4000]);
        assert_eq!(
            statuses(&r.store),
            vec!["rate_limited", "rate_limited", "ok"]
        );
    }

    #[tokio::test]
    async fn three_server_errors_fail_with_three_rows() {
        let r = run(vec![
            Err(LlmError::Server(503)),
            Err(LlmError::Server(503)),
            Err(LlmError::Server(503)),
            Ok(completion(GOOD, None)),
        ])
        .await;
        assert!(matches!(
            r.result,
            Err(BatchFailure::Failed(LlmError::Server(503)))
        ));
        assert_eq!(r.client.requests().len(), 3);
        assert_eq!(r.sleeper.delays(), vec![1500, 4000]);
        assert_eq!(statuses(&r.store), vec!["server", "server", "server"]);
    }

    #[tokio::test]
    async fn bad_json_then_good_reasks_with_json_mode() {
        let r = run(vec![
            Ok(completion("not json at all", Some(0.001))),
            Ok(completion(GOOD, Some(0.002))),
        ])
        .await;
        assert!(r.result.is_ok());
        let reqs = r.client.requests();
        assert_eq!(reqs.len(), 2);
        assert!(!reqs[0].json_mode);
        assert!(reqs[1].json_mode);
        assert!(reqs[1].user_text.ends_with("Reply with JSON only."));
        assert!(!reqs[0].user_text.contains("Reply with JSON only."));
        assert!(r.sleeper.delays().is_empty());
        let rows = rows(&r.store);
        assert_eq!(rows[0].5, "bad_json");
        assert_eq!(rows[0].2, 100); // usage of the failed parse is still recorded
        assert_eq!(rows[0].4, Some(0.001));
        assert_eq!(rows[1].5, "ok");
    }

    #[tokio::test]
    async fn bad_json_twice_fails() {
        let r = run(vec![
            Ok(completion("nope", None)),
            Ok(completion("still nope", None)),
            Ok(completion(GOOD, None)),
        ])
        .await;
        assert!(matches!(
            r.result,
            Err(BatchFailure::Failed(LlmError::BadJson(_)))
        ));
        assert_eq!(r.client.requests().len(), 2);
    }

    #[tokio::test]
    async fn refusal_twice_is_permanent() {
        let r = run(vec![
            Err(LlmError::Refusal),
            Err(LlmError::Refusal),
            Ok(completion(GOOD, None)),
        ])
        .await;
        assert!(matches!(
            r.result,
            Err(BatchFailure::Permanent(LlmError::Refusal))
        ));
        assert_eq!(r.client.requests().len(), 2);
        assert_eq!(statuses(&r.store), vec!["refusal", "refusal"]);
    }

    #[tokio::test]
    async fn zero_tasks_retries_once_then_permanent() {
        let empty = r#"{"overview":"x","tasks":[]}"#;
        let r = run(vec![
            Ok(completion(empty, None)),
            Ok(completion(empty, None)),
        ])
        .await;
        assert!(matches!(
            r.result,
            Err(BatchFailure::Permanent(LlmError::Empty))
        ));
        assert_eq!(statuses(&r.store), vec!["empty", "empty"]);
    }

    #[tokio::test]
    async fn zero_tasks_then_good_succeeds() {
        let r = run(vec![
            Ok(completion(r#"{"tasks":[]}"#, None)),
            Ok(completion(GOOD, None)),
        ])
        .await;
        assert!(r.result.is_ok());
    }

    #[tokio::test]
    async fn model_unavailable_and_rejected_are_permanent_without_retry() {
        let r = run(vec![Err(LlmError::ModelUnavailable)]).await;
        assert!(matches!(
            r.result,
            Err(BatchFailure::Permanent(LlmError::ModelUnavailable))
        ));
        assert_eq!(r.client.requests().len(), 1);
        let r = run(vec![Err(LlmError::Rejected(413))]).await;
        assert!(matches!(
            r.result,
            Err(BatchFailure::Permanent(LlmError::Rejected(413)))
        ));
        assert_eq!(statuses(&r.store), vec!["rejected"]);
    }

    #[tokio::test]
    async fn usage_without_cost_stores_null() {
        let r = run(vec![Ok(completion(GOOD, None))]).await;
        assert!(r.result.is_ok());
        let n: i64 = r
            .store
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM llm_calls WHERE cost_usd IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
    }

    #[tokio::test]
    async fn network_error_is_retried() {
        let r = run(vec![
            Err(LlmError::Network("reset".into())),
            Ok(completion(GOOD, None)),
        ])
        .await;
        assert!(r.result.is_ok());
        assert_eq!(r.sleeper.delays(), vec![1500]);
        assert_eq!(statuses(&r.store), vec!["network", "ok"]);
    }

    #[test]
    fn default_policy_matches_v1() {
        let p = RetryPolicy::default();
        assert_eq!(p.delays_ms, vec![1500, 4000, 9000]);
        assert_eq!(p.max_attempts, 3);
    }

    #[cfg(feature = "tokio")]
    #[tokio::test]
    async fn tokio_sleeper_completes() {
        TokioSleeper.sleep_ms(1).await;
    }

    #[test]
    fn summarise_future_is_send() {
        fn assert_send<T: Send>(_: &T) {}
        let client = FakeLlmClient::new();
        let clock = FakeClock::new(0);
        let sleeper = RecordingSleeper::new();
        let inp = input();
        let policy = RetryPolicy::default();
        let fut = summarise_batch(&client, &clock, &sleeper, &inp, &policy);
        assert_send(&fut);
    }

    #[tokio::test]
    async fn calls_returned_on_failure_and_stamped_per_attempt() {
        let client = FakeLlmClient::new();
        client.push_complete(Err(LlmError::Server(503)));
        client.push_complete(Err(LlmError::Unauthorized));
        let clock = FakeClock::new(10);
        let sleeper = RecordingSleeper::new();
        let report =
            summarise_batch(&client, &clock, &sleeper, &input(), &RetryPolicy::default()).await;
        assert!(matches!(report.result, Err(BatchFailure::Stopped(_))));
        let st: Vec<_> = report.calls.iter().map(|c| c.status).collect();
        assert_eq!(st, vec!["server", "unauthorized"]);
        assert!(report.calls.iter().all(|c| c.kind == CallKind::Pass1
            && c.batch_id == Some(7)
            && c.draft_id.is_none()
            && c.created_at == 10));
    }

    #[test]
    fn call_kinds_match_the_schema_check_values() {
        let s = store();
        let rec = |kind| LlmCallRecord {
            kind,
            batch_id: None,
            draft_id: None,
            model: "m".into(),
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_usd: None,
            status: "ok",
            created_at: 1,
        };
        record_calls(
            &s,
            &[
                rec(CallKind::Pass1),
                rec(CallKind::Pass2),
                rec(CallKind::KeyInfo),
            ],
        )
        .unwrap();
        let kinds: Vec<String> = s
            .conn()
            .prepare("SELECT kind FROM llm_calls ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(kinds, vec!["pass1", "pass2", "key_info"]);
    }

    #[test]
    fn with_draft_id_sets_only_the_draft() {
        let r = LlmCallRecord {
            kind: CallKind::Pass2,
            batch_id: None,
            draft_id: None,
            model: "m".into(),
            prompt_tokens: 1,
            completion_tokens: 2,
            cost_usd: Some(0.1),
            status: "ok",
            created_at: 3,
        };
        let with = r.clone().with_draft_id(9);
        assert_eq!(with.draft_id, Some(9));
        assert_eq!(
            LlmCallRecord {
                draft_id: None,
                ..with
            },
            r
        );
    }

    #[test]
    fn batch_failure_into_error_returns_the_last_error() {
        assert_eq!(
            BatchFailure::Stopped(LlmError::Unauthorized).into_error(),
            LlmError::Unauthorized
        );
        assert_eq!(
            BatchFailure::Failed(LlmError::RateLimited).into_error(),
            LlmError::RateLimited
        );
        assert_eq!(
            BatchFailure::Permanent(LlmError::Refusal).into_error(),
            LlmError::Refusal
        );
    }

    #[test]
    fn batch_input_debug_shows_jpeg_length_not_bytes() {
        let mut inp = input();
        inp.frames[0].jpeg = vec![0xAB; 9];
        let out = format!("{inp:?}");
        assert!(
            out.contains("jpeg_len: 9") && out.contains("jpeg_len: 3"),
            "{out}"
        );
        assert!(!out.contains("171"), "{out}");
        assert!(out.contains("batch_id: 7") && out.contains("model: \"m-main\""));
    }

    #[tokio::test]
    async fn empty_frame_is_rejected_before_any_call() {
        let client = FakeLlmClient::new();
        client.push_complete(Ok(completion(GOOD, None)));
        let mut inp = input();
        inp.frames[1].jpeg.clear();
        let report = summarise_batch(
            &client,
            &FakeClock::new(0),
            &RecordingSleeper::new(),
            &inp,
            &RetryPolicy::default(),
        )
        .await;
        assert!(matches!(
            report.result,
            Err(BatchFailure::Permanent(LlmError::EmptyFrame(1)))
        ));
        assert!(report.calls.is_empty());
        assert!(client.requests().is_empty());
    }

    #[tokio::test]
    async fn run_exposes_calls_matching_rows() {
        let r = run(vec![Ok(completion(GOOD, Some(0.5)))]).await;
        assert_eq!(r.calls.len(), 1);
        assert_eq!(r.calls[0].cost_usd, Some(0.5));
        assert_eq!(rows(&r.store).len(), 1);
    }
}
