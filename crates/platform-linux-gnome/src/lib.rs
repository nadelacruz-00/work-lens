//! GNOME backend. Compiles to an empty crate on other targets so
//! `cargo test --workspace` stays green on every CI runner.
#![cfg(target_os = "linux")]

mod keystore;

pub use keystore::SecretServiceKeystore;
