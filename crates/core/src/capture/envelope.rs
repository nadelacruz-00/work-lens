//! The encrypted envelope of a spilled frame (spec "Frame lifecycle").
//!
//! Layout: `WLF1` magic (4 bytes) + 12-byte nonce + AES-256-GCM ciphertext
//! with its 16-byte tag appended. The nonce is 12 fresh bytes from the OS
//! CSPRNG for every envelope, so a nonce is never reused with a key (the
//! birthday bound of random 96-bit nonces is far above the frames one key
//! ever encrypts). The associated data is the row's id, event id and
//! capture time ([`FrameAad`]): a blob copied onto another row, even one
//! that reuses a deleted row's id, fails to open.
//!
//! The key is the 32-byte frame key from the platform keystore
//! (`ensure_frame_key`), handed in by the caller as a [`FrameKey`]; it is
//! never logged (the [`Secret`] wrapper redacts it).

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, Key, KeyInit, Nonce, Payload};

use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::secret::Secret;

/// First bytes of every spilled frame.
pub const MAGIC: &[u8; 4] = b"WLF1";
/// AES-GCM nonce length.
pub const NONCE_LEN: usize = 12;
/// AES-GCM tag length (appended to the ciphertext).
pub const TAG_LEN: usize = 16;
/// Magic + nonce.
pub const HEADER_LEN: usize = MAGIC.len() + NONCE_LEN;

/// The AES-256 frame key. Its bytes live in a heap-allocated [`Zeroizing`]
/// buffer that is wiped on drop, so moving a `FrameKey` (into an `Option`,
/// a struct, a channel) copies only the pointer and leaves no stale copy of
/// the key in the moved-from slot. It is not `Clone` (borrow it) and never
/// prints. The cipher is built from a reference to these bytes, never from
/// a copy.
pub struct FrameKey(Box<Zeroizing<[u8; 32]>>);

impl FrameKey {
    /// Copies the key out of the keystore's [`Secret`] into a zeroizing heap
    /// buffer (allocated zeroed first, so the key bytes are written there
    /// directly). (`Secret` itself does not zeroize; drop it promptly.)
    pub fn from_secret(secret: &Secret<[u8; 32]>) -> Self {
        let mut bytes = Box::new(Zeroizing::new([0u8; 32]));
        bytes.copy_from_slice(secret.expose());
        Self(bytes)
    }
}

#[cfg(test)]
impl FrameKey {
    /// Where the key bytes live (tests check that moves leave them there).
    fn bytes_ptr(&self) -> *const u8 {
        self.0.as_ptr()
    }
}

impl std::fmt::Debug for FrameKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FrameKey([redacted])")
    }
}

impl ZeroizeOnDrop for FrameKey {}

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

/// What a spilled frame's envelope is bound to: its row id, event and
/// capture time (stable for the life of the row).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameAad {
    pub frame_id: i64,
    pub event_id: i64,
    pub captured_at_ms: i64,
}

impl FrameAad {
    /// `frame_id || event_id || captured_at_ms`, each little-endian.
    pub fn bytes(&self) -> [u8; 24] {
        let mut out = [0u8; 24];
        out[..8].copy_from_slice(&self.frame_id.to_le_bytes());
        out[8..16].copy_from_slice(&self.event_id.to_le_bytes());
        out[16..].copy_from_slice(&self.captured_at_ms.to_le_bytes());
        out
    }
}

/// Encrypts `plaintext` for frame row `frame_id` with a fresh random nonce.
pub fn seal(key: &FrameKey, aad: &FrameAad, plaintext: &[u8]) -> Result<Vec<u8>, EnvelopeError> {
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|_| EnvelopeError::Random)?;
    let ciphertext = cipher(key)
        .encrypt(
            &Nonce::<Aes256Gcm>::from(nonce),
            Payload {
                msg: plaintext,
                aad: &aad.bytes(),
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
pub fn open(key: &FrameKey, aad: &FrameAad, envelope: &[u8]) -> Result<Vec<u8>, EnvelopeError> {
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
                aad: &aad.bytes(),
            },
        )
        .map_err(|_| EnvelopeError::Auth)
}

fn cipher(key: &FrameKey) -> Aes256Gcm {
    // A reference cast, not a copy: the only key bytes stay in `key`.
    let bytes: &[u8; 32] = &key.0;
    let key: &Key<Aes256Gcm> = bytes.into();
    Aes256Gcm::new(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aad(frame_id: i64) -> FrameAad {
        FrameAad {
            frame_id,
            event_id: 3,
            captured_at_ms: 1_800_000_000_000,
        }
    }

    fn key(b: u8) -> FrameKey {
        FrameKey::from_secret(&Secret::new([b; 32]))
    }

    #[test]
    fn sealed_frame_starts_with_the_header_and_never_equals_the_plaintext() {
        let plain = b"\xFF\xD8\xFFjpeg bytes".to_vec();
        let env = seal(&key(7), &aad(42), &plain).unwrap();
        assert_eq!(&env[..4], MAGIC);
        assert_eq!(env.len(), HEADER_LEN + plain.len() + TAG_LEN);
        assert_ne!(env, plain);
        assert!(
            !env.windows(plain.len()).any(|w| w == plain.as_slice()),
            "the plaintext must not appear inside the envelope"
        );
        assert_eq!(open(&key(7), &aad(42), &env).unwrap(), plain);
    }

    #[test]
    fn every_seal_uses_a_fresh_nonce() {
        let a = seal(&key(1), &aad(1), b"same").unwrap();
        let b = seal(&key(1), &aad(1), b"same").unwrap();
        assert_ne!(a[MAGIC.len()..HEADER_LEN], b[MAGIC.len()..HEADER_LEN]);
        assert_ne!(a, b);
    }

    #[test]
    fn wrong_key_other_row_tampering_and_bad_headers_fail_to_open() {
        let env = seal(&key(1), &aad(5), b"frame").unwrap();
        assert_eq!(open(&key(2), &aad(5), &env), Err(EnvelopeError::Auth));
        assert_eq!(open(&key(1), &aad(6), &env), Err(EnvelopeError::Auth));
        let mut flipped = env.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 1;
        assert_eq!(open(&key(1), &aad(5), &flipped), Err(EnvelopeError::Auth));
        let mut magic = env.clone();
        magic[0] = b'X';
        assert_eq!(
            open(&key(1), &aad(5), &magic),
            Err(EnvelopeError::Malformed)
        );
        assert_eq!(
            open(&key(1), &aad(5), &env[..HEADER_LEN + TAG_LEN - 1]),
            Err(EnvelopeError::Malformed)
        );
    }

    #[test]
    fn a_blob_moved_to_a_reused_row_id_with_another_event_or_time_fails_to_open() {
        let env = seal(&key(1), &aad(5), b"frame").unwrap();
        let other_event = FrameAad {
            event_id: 4,
            ..aad(5)
        };
        let other_time = FrameAad {
            captured_at_ms: aad(5).captured_at_ms + 1,
            ..aad(5)
        };
        assert_eq!(open(&key(1), &other_event, &env), Err(EnvelopeError::Auth));
        assert_eq!(open(&key(1), &other_time, &env), Err(EnvelopeError::Auth));
        assert_eq!(open(&key(1), &aad(5), &env).unwrap(), b"frame");
    }

    #[test]
    fn moving_a_frame_key_never_copies_its_bytes() {
        // The bytes live on the heap: a move copies only the pointer, so no
        // stale copy of the key is left behind in a moved-from slot.
        assert_eq!(
            std::mem::size_of::<FrameKey>(),
            std::mem::size_of::<usize>()
        );
        let k = key(0x5A);
        let at = k.bytes_ptr();
        let moved = Some(k);
        let moved = vec![moved];
        assert_eq!(moved[0].as_ref().unwrap().bytes_ptr(), at);
    }

    #[test]
    fn the_frame_key_zeroizes_on_drop_and_never_prints() {
        fn zeroizes_on_drop<T: zeroize::ZeroizeOnDrop>() {}
        zeroizes_on_drop::<FrameKey>();
        let k = key(0xAB);
        let shown = format!("{k:?}");
        assert!(!shown.contains("171") && !shown.contains("ab"), "{shown}");
        assert_eq!(shown, "FrameKey([redacted])");
    }
}
