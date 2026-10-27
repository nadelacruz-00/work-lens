//! Recorded fake LLM client: scripted results in, received requests out.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::client::{KeyInfo, LlmClient};
use super::error::LlmError;
use super::types::{LlmCompletion, LlmRequest};
use crate::BoxFuture;

#[derive(Default)]
struct State {
    completions: VecDeque<Result<LlmCompletion, LlmError>>,
    key_infos: VecDeque<Result<KeyInfo, LlmError>>,
    requests: Vec<LlmRequest>,
}

/// Replays queued results in order and records every request it receives.
/// An exhausted queue yields `LlmError::Network("fake: no scripted response")`.
#[derive(Default)]
pub struct FakeLlmClient {
    state: Mutex<State>,
}

impl std::fmt::Debug for FakeLlmClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeLlmClient").finish_non_exhaustive()
    }
}

impl FakeLlmClient {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn push_complete(&self, result: Result<LlmCompletion, LlmError>) -> &Self {
        self.lock().completions.push_back(result);
        self
    }

    pub fn push_key_info(&self, result: Result<KeyInfo, LlmError>) -> &Self {
        self.lock().key_infos.push_back(result);
        self
    }

    /// Every request passed to `complete`, in call order.
    pub fn requests(&self) -> Vec<LlmRequest> {
        self.lock().requests.clone()
    }

    /// Scripted `complete` results not yet consumed.
    pub fn remaining_completions(&self) -> usize {
        self.lock().completions.len()
    }
}

fn exhausted() -> LlmError {
    LlmError::Network("fake: no scripted response".into())
}

impl LlmClient for FakeLlmClient {
    fn complete<'a>(
        &'a self,
        req: &'a LlmRequest,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>> {
        Box::pin(async move {
            let mut s = self.lock();
            s.requests.push(req.clone());
            s.completions
                .pop_front()
                .unwrap_or_else(|| Err(exhausted()))
        })
    }

    fn key_info<'a>(&'a self) -> BoxFuture<'a, Result<KeyInfo, LlmError>> {
        Box::pin(async move {
            self.lock()
                .key_infos
                .pop_front()
                .unwrap_or_else(|| Err(exhausted()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::types::LlmUsage;

    fn req(model: &str) -> LlmRequest {
        LlmRequest {
            model: model.into(),
            fallback_models: vec![],
            system_prompt: "s".into(),
            user_text: "u".into(),
            images: vec![],
            json_mode: true,
        }
    }

    fn ok(content: &str) -> LlmCompletion {
        LlmCompletion {
            content: content.into(),
            model: "m".into(),
            usage: LlmUsage::default(),
        }
    }

    #[tokio::test]
    async fn replays_in_order_and_records_requests() {
        let fake = FakeLlmClient::new();
        fake.push_complete(Ok(ok("a")))
            .push_complete(Err(LlmError::RateLimited));
        assert_eq!(fake.complete(&req("m1")).await.unwrap().content, "a");
        assert_eq!(fake.complete(&req("m2")).await, Err(LlmError::RateLimited));
        let seen = fake.requests();
        assert_eq!(seen.len(), 2);
        assert_eq!(
            (seen[0].model.as_str(), seen[1].model.as_str()),
            ("m1", "m2")
        );
        assert_eq!(fake.remaining_completions(), 0);
    }

    #[tokio::test]
    async fn key_info_queue_is_separate_and_exhaustion_errors() {
        let fake = FakeLlmClient::new();
        fake.push_key_info(Err(LlmError::Unauthorized));
        assert_eq!(fake.key_info().await, Err(LlmError::Unauthorized));
        assert!(matches!(fake.key_info().await, Err(LlmError::Network(_))));
        assert!(matches!(
            fake.complete(&req("m")).await,
            Err(LlmError::Network(_))
        ));
    }
}
