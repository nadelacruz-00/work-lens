//! LLM pipeline types, errors, response parsing and prompt building.

pub mod client;
pub mod error;
#[cfg(any(test, feature = "test-util"))]
pub mod fake;
pub mod parse;
pub mod pass1_prompt;
pub mod timeline;
pub mod types;

pub use client::{KeyInfo, LlmClient, OpenRouterClient};
#[cfg(any(test, feature = "test-util"))]
pub use fake::FakeLlmClient;
