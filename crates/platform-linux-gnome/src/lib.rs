//! GNOME backend: the WorkLens GNOME Shell extension's D-Bus client and the
//! Secret Service keystore. Compiles to an empty crate on other targets so
//! `cargo test --workspace` stays green on every CI runner.
#![cfg(target_os = "linux")]

mod client;
#[cfg(any(test, feature = "test-util"))]
pub mod introspect;
mod keystore;
mod pair_file;
mod probe;
pub mod protocol;
mod sleep;
#[cfg(feature = "test-util")]
pub mod testing;

pub use client::{BusTarget, DEFAULT_RELINK_INTERVAL, GnomeConfig, GnomePlatform, LinkStatus};
pub use keystore::{SecretServiceKeystore, probe_outcome as keystore_probe_outcome};
pub use pair_file::{
    PairFileState, default_pair_file, default_pair_file_from_env, ensure_pair_file,
    inspect_pair_file,
};
pub use probe::{ExtensionProbeResult, probe_extension};
