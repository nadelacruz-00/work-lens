//! WorkLens core: no OS calls live here.

use std::future::Future;
use std::pin::Pin;

pub mod anonymise;
pub mod browser_protocol;
pub mod capture;
pub mod diagnostics;
pub mod eod;
pub mod events;
pub mod fixtures;
pub mod format;
pub mod import_v1;
pub mod leak;
pub mod llm;
pub mod pairing;
pub mod paths;
pub mod projects;
pub mod reports;
pub mod rules;
pub mod secret;
#[cfg(feature = "tokio")]
pub mod session;
pub mod settings;
pub mod store;
pub mod tasks;
pub mod telemetry;
#[cfg(test)]
mod test_logs;
pub mod time;

/// Boxed `Send` future returned by async trait methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
