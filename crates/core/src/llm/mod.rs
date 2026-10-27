//! LLM pipeline types, errors, response parsing and prompt building.

pub mod client;
pub mod error;
#[cfg(any(test, feature = "test-util"))]
pub mod fake;
pub mod parse;
pub mod pass1_prompt;
pub mod summarise;
pub mod timeline;
pub mod types;

pub use client::{KeyInfo, LlmClient, OpenRouterClient};
#[cfg(any(test, feature = "test-util"))]
pub use fake::FakeLlmClient;
#[cfg(any(test, feature = "test-util"))]
pub use summarise::RecordingSleeper;
#[cfg(feature = "tokio")]
pub use summarise::TokioSleeper;
pub use summarise::{
    BatchFailure, BatchInput, BatchOutcome, CallKind, LlmCallRecord, RetryPolicy, Sleeper,
    SummariseReport, record_calls, summarise_batch,
};

/// A prompt file embedded with `include_str!`, with CRLF line endings
/// normalised to LF and trailing whitespace trimmed, so a build from a CRLF
/// checkout sends the same bytes the snapshots and the live eval cover.
pub(crate) fn prompt_text(raw: &str) -> String {
    raw.replace("\r\n", "\n").trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::prompt_text;

    #[test]
    fn prompt_text_normalises_crlf_and_trims() {
        assert_eq!(prompt_text("a\r\nb\r\n\r\n"), "a\nb");
        assert_eq!(prompt_text("a\nb\n"), "a\nb");
    }
}
