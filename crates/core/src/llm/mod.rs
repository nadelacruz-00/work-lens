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
    BatchFailure, BatchInput, BatchOutcome, LlmCallRecord, RetryPolicy, Sleeper, SummariseReport,
    record_calls, summarise_batch,
};
