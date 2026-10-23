//! The encrypted envelope of a spilled frame (spec "Frame lifecycle").
//!
//! Layout: `WLF1` magic (4 bytes) + 12-byte nonce + AES-256-GCM ciphertext
//! with its 16-byte tag appended. The nonce is 12 fresh bytes from the OS
//! CSPRNG for every envelope, so a nonce is never reused with a key (the
//! birthday bound of random 96-bit nonces is far above the frames one key
//! ever encrypts). The frame row id is the associated data: a blob copied
//! onto another row fails to open.
//!
//! The key is the 32-byte frame key from the platform keystore
//! (`ensure_frame_key`), handed in by the caller as a [`FrameKey`]; it is
//! never logged (the [`Secret`] wrapper redacts it).

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, Key, KeyInit, Nonce, Payload};

use crate::secret::Secret;

/// First bytes of every spilled frame.
pub const MAGIC: &[u8; 4] = b"WLF1";
/// AES-GCM nonce length.
pub const NONCE_LEN: usize = 12;
/// AES-GCM tag length (appended to the ciphertext).
pub const TAG_LEN: usize = 16;
/// Magic + nonce.
pub const HEADER_LEN: usize = MAGIC.len() + NONCE_LEN;

/// The AES-256 frame key.
pub type FrameKey = Secret<[u8; 32]>;

/// Envelope failures. Messages never contain key or frame bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EnvelopeError {
    #[error("random generator failed")]
    Random,
    #[error("frame encryption failed")]
    Encrypt,
    #[error("frame envelope is malformed")]
    Malformed,
    #[error("frame envelope failed to authenticate")]
    Auth,
}

/// Encrypts `plaintext` for frame row `frame_id` with a fresh random nonce.
pub fn seal(key: &FrameKey, frame_id: i64, plaintext: &[u8]) -> Result<Vec<u8>, EnvelopeError> {
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|_| EnvelopeError::Random)?;
    let ciphertext = cipher(key)
        .encrypt(
            &Nonce::<Aes256Gcm>::from(nonce),
            Payload {
                msg: plaintext,
                aad: &frame_id.to_le_bytes(),
            },
        )
        .map_err(|_| EnvelopeError::Encrypt)?;
    let mut out = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypts an envelope made by [`seal`] for the same frame row.
pub fn open(key: &FrameKey, frame_id: i64, envelope: &[u8]) -> Result<Vec<u8>, EnvelopeError> {
    if envelope.len() < HEADER_LEN + TAG_LEN || !envelope.starts_with(MAGIC) {
        return Err(EnvelopeError::Malformed);
    }
    let (header, ciphertext) = envelope.split_at(HEADER_LEN);
    let nonce: [u8; NONCE_LEN] = header[MAGIC.len()..]
        .try_into()
        .map_err(|_| EnvelopeError::Malformed)?;
    cipher(key)
        .decrypt(
            &Nonce::<Aes256Gcm>::from(nonce),
            Payload {
                msg: ciphertext,
                aad: &frame_id.to_le_bytes(),
            },
        )
        .map_err(|_| EnvelopeError::Auth)
}

fn cipher(key: &FrameKey) -> Aes256Gcm {
    Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key.expose()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: u8) -> FrameKey {
        Secret::new([b; 32])
    }

    #[test]
    fn sealed_frame_starts_with_the_header_and_never_equals_the_plaintext() {
        let plain = b"\xFF\xD8\xFFjpeg bytes".to_vec();
        let env = seal(&key(7), 42, &plain).unwrap();
        assert_eq!(&env[..4], MAGIC);
        assert_eq!(env.len(), HEADER_LEN + plain.len() + TAG_LEN);
        assert_ne!(env, plain);
        assert!(
            !env.windows(plain.len()).any(|w| w == plain.as_slice()),
            "the plaintext must not appear inside the envelope"
        );
        assert_eq!(open(&key(7), 42, &env).unwrap(), plain);
    }

    #[test]
    fn every_seal_uses_a_fresh_nonce() {
        let a = seal(&key(1), 1, b"same").unwrap();
        let b = seal(&key(1), 1, b"same").unwrap();
        assert_ne!(a[MAGIC.len()..HEADER_LEN], b[MAGIC.len()..HEADER_LEN]);
        assert_ne!(a, b);
    }

    #[test]
    fn wrong_key_other_row_tampering_and_bad_headers_fail_to_open() {
        let env = seal(&key(1), 5, b"frame").unwrap();
        assert_eq!(open(&key(2), 5, &env), Err(EnvelopeError::Auth));
        assert_eq!(open(&key(1), 6, &env), Err(EnvelopeError::Auth));
        let mut flipped = env.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 1;
        assert_eq!(open(&key(1), 5, &flipped), Err(EnvelopeError::Auth));
        let mut magic = env.clone();
        magic[0] = b'X';
        assert_eq!(open(&key(1), 5, &magic), Err(EnvelopeError::Malformed));
        assert_eq!(
            open(&key(1), 5, &env[..HEADER_LEN + TAG_LEN - 1]),
            Err(EnvelopeError::Malformed)
        );
    }
}
