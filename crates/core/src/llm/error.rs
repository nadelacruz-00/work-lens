//! Errors produced by the LLM pipeline.

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Error)]
pub enum LlmError {
    #[error("request timed out")]
    Timeout,
    #[error("server error (HTTP {0})")]
    Server(u16),
    #[error("rate limited")]
    RateLimited,
    #[error("unauthorized: check the API key")]
    Unauthorized,
    #[error("out of credits")]
    NoCredits,
    #[error("model unavailable")]
    ModelUnavailable,
    #[error("model returned invalid JSON: {0}")]
    BadJson(String),
    #[error("model refused the request")]
    Refusal,
    #[error("model returned an empty response")]
    Empty,
    #[error("model returned invalid frame indices")]
    BadIndices,
    #[error("request rejected (HTTP {0})")]
    Rejected(u16),
    #[error("network error: {0}")]
    Network(String),
}

impl LlmError {
    /// Whether retrying the same request may succeed.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Timeout | Self::Server(_) | Self::RateLimited | Self::Network(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retryable_classification() {
        let retryable = [
            LlmError::Timeout,
            LlmError::Server(503),
            LlmError::RateLimited,
            LlmError::Network("reset".into()),
        ];
        let fatal = [
            LlmError::Unauthorized,
            LlmError::NoCredits,
            LlmError::ModelUnavailable,
            LlmError::BadJson("x".into()),
            LlmError::Refusal,
            LlmError::Empty,
            LlmError::BadIndices,
            LlmError::Rejected(400),
        ];
        assert!(retryable.iter().all(LlmError::is_retryable));
        assert!(fatal.iter().all(|e| !e.is_retryable()));
    }
}
