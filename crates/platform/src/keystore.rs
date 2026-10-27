//! Keystore abstraction: holds the frame key and the OpenRouter API key.
//! When the keystore is locked or absent, callers pause capture and never
//! write plaintext.

use worklens_core::{BoxFuture, secret::Secret};

/// The secrets WorkLens keeps in the OS keystore.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretItem {
    /// AES key that encrypts frames spilled to disk.
    FrameKey,
    /// The user's OpenRouter API key.
    OpenRouterApiKey,
}

/// Keystore failures. Messages never contain secret values.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum KeystoreError {
    /// Locked or absent keystore; capture pauses and retries.
    #[error("keystore unavailable: {0}")]
    Unavailable(String),
    /// Any other backend failure.
    #[error("keystore backend error: {0}")]
    Backend(String),
}

/// OS keystore access.
pub trait Keystore: Send + Sync {
    fn get(
        &self,
        item: SecretItem,
    ) -> BoxFuture<'_, Result<Option<Secret<Vec<u8>>>, KeystoreError>>;
    fn set<'a>(
        &'a self,
        item: SecretItem,
        value: &'a [u8],
    ) -> BoxFuture<'a, Result<(), KeystoreError>>;
    fn delete(&self, item: SecretItem) -> BoxFuture<'_, Result<(), KeystoreError>>;
}

/// Returns the frame key, creating a random 32-byte key when missing.
pub async fn ensure_frame_key(ks: &dyn Keystore) -> Result<Secret<[u8; 32]>, KeystoreError> {
    if let Some(existing) = ks.get(SecretItem::FrameKey).await? {
        let bytes: [u8; 32] = existing
            .expose()
            .as_slice()
            .try_into()
            .map_err(|_| KeystoreError::Backend("frame key has wrong length".into()))?;
        return Ok(Secret::new(bytes));
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key)
        .map_err(|_| KeystoreError::Backend("random generator failed".into()))?;
    ks.set(SecretItem::FrameKey, &key).await?;
    Ok(Secret::new(key))
}

#[cfg(any(test, feature = "test-util"))]
pub use fakes::{MemoryKeystore, UnavailableKeystore};

#[cfg(any(test, feature = "test-util"))]
mod fakes {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// In-memory keystore for tests.
    #[derive(Default)]
    pub struct MemoryKeystore {
        items: Mutex<HashMap<SecretItem, Vec<u8>>>,
    }

    impl MemoryKeystore {
        pub fn new() -> Self {
            Self::default()
        }

        fn lock(
            &self,
        ) -> Result<std::sync::MutexGuard<'_, HashMap<SecretItem, Vec<u8>>>, KeystoreError>
        {
            self.items
                .lock()
                .map_err(|_| KeystoreError::Backend("memory keystore poisoned".into()))
        }
    }

    impl Keystore for MemoryKeystore {
        fn get(
            &self,
            item: SecretItem,
        ) -> BoxFuture<'_, Result<Option<Secret<Vec<u8>>>, KeystoreError>> {
            Box::pin(async move { Ok(self.lock()?.get(&item).cloned().map(Secret::new)) })
        }
        fn set<'a>(
            &'a self,
            item: SecretItem,
            value: &'a [u8],
        ) -> BoxFuture<'a, Result<(), KeystoreError>> {
            Box::pin(async move {
                self.lock()?.insert(item, value.to_vec());
                Ok(())
            })
        }
        fn delete(&self, item: SecretItem) -> BoxFuture<'_, Result<(), KeystoreError>> {
            Box::pin(async move {
                self.lock()?.remove(&item);
                Ok(())
            })
        }
    }

    /// A keystore that is always locked/absent.
    #[derive(Debug, Default)]
    pub struct UnavailableKeystore;

    fn unavailable() -> KeystoreError {
        KeystoreError::Unavailable("keystore locked or absent".into())
    }

    impl Keystore for UnavailableKeystore {
        fn get(
            &self,
            _: SecretItem,
        ) -> BoxFuture<'_, Result<Option<Secret<Vec<u8>>>, KeystoreError>> {
            Box::pin(async { Err(unavailable()) })
        }
        fn set<'a>(
            &'a self,
            _: SecretItem,
            _: &'a [u8],
        ) -> BoxFuture<'a, Result<(), KeystoreError>> {
            Box::pin(async { Err(unavailable()) })
        }
        fn delete(&self, _: SecretItem) -> BoxFuture<'_, Result<(), KeystoreError>> {
            Box::pin(async { Err(unavailable()) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_keystore_roundtrip() {
        let ks = MemoryKeystore::new();
        assert!(
            ks.get(SecretItem::OpenRouterApiKey)
                .await
                .unwrap()
                .is_none()
        );
        ks.set(SecretItem::OpenRouterApiKey, b"sk-or-x")
            .await
            .unwrap();
        let got = ks.get(SecretItem::OpenRouterApiKey).await.unwrap().unwrap();
        assert_eq!(got.expose().as_slice(), b"sk-or-x");
        ks.delete(SecretItem::OpenRouterApiKey).await.unwrap();
        assert!(
            ks.get(SecretItem::OpenRouterApiKey)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn ensure_frame_key_creates_once_then_reuses() {
        let ks = MemoryKeystore::new();
        let a = ensure_frame_key(&ks).await.unwrap();
        let b = ensure_frame_key(&ks).await.unwrap();
        assert_eq!(a.expose(), b.expose());
        assert_ne!(a.expose(), &[0u8; 32]);
    }

    #[tokio::test]
    async fn ensure_frame_key_rejects_wrong_length() {
        let ks = MemoryKeystore::new();
        ks.set(SecretItem::FrameKey, b"short").await.unwrap();
        let err = ensure_frame_key(&ks).await.unwrap_err();
        assert_eq!(
            err,
            KeystoreError::Backend("frame key has wrong length".into())
        );
    }

    #[tokio::test]
    async fn unavailable_keystore_fails_ensure_frame_key() {
        let err = ensure_frame_key(&UnavailableKeystore).await.unwrap_err();
        assert!(matches!(err, KeystoreError::Unavailable(_)));
    }
}
