//! Frame capture helpers shared by the platform crates.

pub mod dhash;

/// Errors raised while processing captured frames.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    /// The bytes were empty or not a decodable image.
    #[error("image decode failed: {0}")]
    Decode(String),
}
