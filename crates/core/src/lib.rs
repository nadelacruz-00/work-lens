//! WorkLens core: no OS calls live here.

use std::future::Future;
use std::pin::Pin;

pub mod capture;
pub mod format;
pub mod leak;
pub mod llm;
pub mod rules;
pub mod secret;
pub mod store;
pub mod time;

/// Boxed `Send` future returned by async trait methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
