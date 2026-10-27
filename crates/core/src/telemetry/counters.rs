//! Process-wide counters for the Diagnostics panel.

use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};

/// A monotonic counter.
#[derive(Debug, Default)]
pub struct Counter(AtomicU64);

impl Counter {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    pub fn inc(&self) {
        self.add(1);
    }

    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

macro_rules! counters {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {
        /// Everything the diagnostics view counts.
        #[derive(Debug, Default)]
        pub struct Counters {
            $($(#[$doc])* pub $name: Counter,)+
        }

        /// A serialisable copy of [`Counters`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
        pub struct CountersSnapshot {
            $(pub $name: u64,)+
        }

        impl Counters {
            pub const fn new() -> Self {
                Self { $($name: Counter::new(),)+ }
            }

            pub fn snapshot(&self) -> CountersSnapshot {
                CountersSnapshot { $($name: self.$name.get(),)+ }
            }
        }
    };
}

counters! {
    /// A frame passed the dedup check and went to the frame store.
    frames_captured,
    /// A capture was not taken or not kept (paused, focus moved, failed).
    frames_skipped,
    /// A frame was dropped as unchanged since the previous one.
    frames_deduped,
    /// Frames spilled encrypted.
    frames_spilled,
    /// Frame rows purged (discarded, expired, hidden, or lost).
    frames_purged,
    batches_ok,
    batches_failed,
    batches_permanent,
    /// A focus settled as Allow.
    gate_allowed,
    /// A focus settled as Deny.
    gate_denied,
    /// A browser focus waited its full time and was denied (no work signal).
    gate_timeout,
    /// The browser helper connected (the first connect included).
    helper_connects,
    /// The GNOME extension link became paired (the first link included).
    extension_relinks,
    /// Capture paused because the keystore was locked or absent.
    keystore_pauses,
}

static COUNTERS: Counters = Counters::new();

/// The process-wide counters.
pub fn counters() -> &'static Counters {
    &COUNTERS
}
