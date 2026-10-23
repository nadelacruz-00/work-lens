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
    /// A batch frame (by index) has no JPEG data; nothing was sent.
    #[error("frame {0} has no image data")]
    EmptyFrame(u32),
    #[error("request rejected (HTTP {0})")]
    Rejected(u16),
    #[error("network error: {0}")]
    Network(String),
}

impl LlmError {
    /// `BadJson` for a serde error, built from its category and position
    /// only: serde's own message can quote the offending value (model text,
    /// which may name clients), and these errors end up in logs.
    pub fn bad_json(e: &serde_json::Error) -> Self {
        use serde_json::error::Category;
        let what = match e.classify() {
            Category::Io => "io error",
            Category::Syntax => "syntax error",
            Category::Data => "data error",
            Category::Eof => "unexpected end of input",
        };
        // `from_value` errors carry no position (line 0).
        Self::BadJson(if e.line() == 0 {
            what.to_string()
        } else {
            format!("{what} at line {} column {}", e.line(), e.column())
        })
    }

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
            LlmError::EmptyFrame(0),
            LlmError::Rejected(400),
        ];
        assert!(retryable.iter().all(LlmError::is_retryable));
        assert!(fatal.iter().all(|e| !e.is_retryable()));
    }

    #[test]
    fn bad_json_names_category_and_position_but_never_the_value() {
        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct S {
            n: i64,
        }
        let e = serde_json::from_str::<S>(r#"{"n": "Acme Secret Project"}"#).unwrap_err();
        let LlmError::BadJson(msg) = LlmError::bad_json(&e) else {
            panic!("not BadJson");
        };
        assert_eq!(msg, "data error at line 1 column 27");
        let e = serde_json::from_str::<S>(r#"{"zz_unknown_field": 1}"#).unwrap_err();
        assert!(!LlmError::bad_json(&e).to_string().contains("n`"));
        let e = serde_json::from_str::<S>("{\"n\": xyz}").unwrap_err();
        assert_eq!(
            LlmError::bad_json(&e),
            LlmError::BadJson(format!("syntax error at line 1 column {}", e.column()))
        );
        let e = serde_json::from_str::<S>("{\"n\": ").unwrap_err();
        assert!(
            LlmError::bad_json(&e)
                .to_string()
                .contains("unexpected end of input")
        );
    }
}
