//! Secret Service (GNOME Keyring) keystore over D-Bus, via `oo7`'s async
//! `dbus` API with its tokio runtime feature.

use oo7::dbus::{Error as DbusError, Service, ServiceError};
use worklens_core::{BoxFuture, secret::Secret};
use worklens_platform::{Keystore, KeystoreError, SecretItem};

const APPLICATION: &str = "com.nadelacruz.worklens";

/// Keystore backed by the user's default Secret Service collection.
#[derive(Debug, Default)]
pub struct SecretServiceKeystore;

impl SecretServiceKeystore {
    pub fn new() -> Self {
        Self
    }

    /// Whether the default collection exists and is unlocked, without
    /// reading any item (the doctor's check). It only looks the alias up:
    /// a missing default collection is never created (creating one prompts)
    /// and a locked one is never unlocked. Both are `Unavailable`.
    pub async fn check_available(&self) -> Result<(), KeystoreError> {
        let service = Service::new().await.map_err(|e| map_error(&e))?;
        let collection = service
            .with_alias(Service::DEFAULT_COLLECTION)
            .await
            .map_err(|e| map_error(&e))?;
        let locked = match collection {
            Some(c) => Some(c.is_locked().await.map_err(|e| map_error(&e))?),
            None => None,
        };
        probe_outcome(locked)
    }
}

/// The probe's verdict from the default collection's lock state (`None`:
/// there is no default collection).
pub fn probe_outcome(locked: Option<bool>) -> Result<(), KeystoreError> {
    match locked {
        None => Err(KeystoreError::Unavailable("no default keyring".into())),
        Some(true) => Err(KeystoreError::Unavailable(
            "secret service is locked".into(),
        )),
        Some(false) => Ok(()),
    }
}

fn item_name(item: SecretItem) -> &'static str {
    match item {
        SecretItem::FrameKey => "frame-key",
        SecretItem::OpenRouterApiKey => "openrouter-api-key",
    }
}

fn item_label(item: SecretItem) -> &'static str {
    match item {
        SecretItem::FrameKey => "WorkLens frame key",
        SecretItem::OpenRouterApiKey => "WorkLens OpenRouter API key",
    }
}

fn attributes(item: SecretItem) -> [(&'static str, &'static str); 2] {
    [("application", APPLICATION), ("item", item_name(item))]
}

/// Maps oo7 errors: locked, dismissed or absent service is `Unavailable`.
/// The messages come from oo7's error types, which never carry secret values.
fn map_error(err: &DbusError) -> KeystoreError {
    match err {
        DbusError::ZBus(e) => KeystoreError::Unavailable(format!("secret service: {e}")),
        DbusError::Service(ServiceError::IsLocked(_)) => {
            KeystoreError::Unavailable("secret service is locked".into())
        }
        DbusError::Service(ServiceError::NoSession(_)) => {
            KeystoreError::Unavailable("secret service session lost".into())
        }
        DbusError::Dismissed => KeystoreError::Unavailable("unlock prompt dismissed".into()),
        DbusError::IO(_) => KeystoreError::Unavailable("secret service unreachable".into()),
        DbusError::Deleted | DbusError::NotFound(_) => {
            KeystoreError::Unavailable("default collection missing".into())
        }
        other => KeystoreError::Backend(format!("secret service: {other}")),
    }
}

/// Connects and returns the default collection (created when missing, for
/// real reads and writes only), failing with `Unavailable`
/// when it is locked (no unlock prompt is raised from a background capture).
async fn open_collection() -> Result<oo7::dbus::Collection, KeystoreError> {
    let service = Service::new().await.map_err(|e| map_error(&e))?;
    let collection = service
        .default_collection()
        .await
        .map_err(|e| map_error(&e))?;
    if collection.is_locked().await.map_err(|e| map_error(&e))? {
        return Err(KeystoreError::Unavailable(
            "secret service is locked".into(),
        ));
    }
    Ok(collection)
}

impl Keystore for SecretServiceKeystore {
    fn get(
        &self,
        item: SecretItem,
    ) -> BoxFuture<'_, Result<Option<Secret<Vec<u8>>>, KeystoreError>> {
        Box::pin(async move {
            let collection = open_collection().await?;
            let found = collection
                .search_items(&attributes(item))
                .await
                .map_err(|e| map_error(&e))?;
            let Some(entry) = found.first() else {
                return Ok(None);
            };
            let secret = entry.secret().await.map_err(|e| map_error(&e))?;
            Ok(Some(Secret::new(secret.as_bytes().to_vec())))
        })
    }

    fn set<'a>(
        &'a self,
        item: SecretItem,
        value: &'a [u8],
    ) -> BoxFuture<'a, Result<(), KeystoreError>> {
        Box::pin(async move {
            let collection = open_collection().await?;
            collection
                .create_item(
                    item_label(item),
                    &attributes(item),
                    oo7::Secret::blob(value),
                    true,
                    None,
                )
                .await
                .map_err(|e| map_error(&e))?;
            Ok(())
        })
    }

    fn delete(&self, item: SecretItem) -> BoxFuture<'_, Result<(), KeystoreError>> {
        Box::pin(async move {
            let collection = open_collection().await?;
            let found = collection
                .search_items(&attributes(item))
                .await
                .map_err(|e| map_error(&e))?;
            for entry in found {
                entry.delete(None).await.map_err(|e| map_error(&e))?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worklens_platform::ensure_frame_key;

    #[test]
    fn attributes_name_the_app_and_the_item() {
        assert_eq!(
            attributes(SecretItem::FrameKey),
            [
                ("application", "com.nadelacruz.worklens"),
                ("item", "frame-key")
            ]
        );
        assert_eq!(
            attributes(SecretItem::OpenRouterApiKey)[1],
            ("item", "openrouter-api-key")
        );
    }

    #[test]
    fn locked_dismissed_and_unreachable_map_to_unavailable() {
        for e in [
            DbusError::Service(ServiceError::IsLocked("x".into())),
            DbusError::Dismissed,
            DbusError::IO(std::io::Error::other("no bus")),
        ] {
            assert!(
                matches!(map_error(&e), KeystoreError::Unavailable(_)),
                "{e:?}"
            );
        }
        assert!(matches!(
            map_error(&DbusError::Service(ServiceError::NoSuchObject("x".into()))),
            KeystoreError::Backend(_)
        ));
    }

    #[test]
    fn the_probe_maps_a_missing_or_locked_default_keyring_to_unavailable() {
        let msg = |r: Result<(), KeystoreError>| match r {
            Err(KeystoreError::Unavailable(m)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(msg(probe_outcome(None)), "no default keyring");
        assert_eq!(msg(probe_outcome(Some(true))), "secret service is locked");
        assert!(probe_outcome(Some(false)).is_ok());
    }

    // Touches the user's real keyring (creates and deletes a WorkLens item),
    // so it never runs by default.
    #[tokio::test]
    #[ignore = "touches the user's real keyring; run manually"]
    async fn real_keyring_roundtrip() {
        let ks = SecretServiceKeystore::new();
        ks.set(SecretItem::OpenRouterApiKey, b"test-value")
            .await
            .unwrap();
        let got = ks.get(SecretItem::OpenRouterApiKey).await.unwrap().unwrap();
        assert_eq!(got.expose().as_slice(), b"test-value");
        ks.delete(SecretItem::OpenRouterApiKey).await.unwrap();
        assert!(
            ks.get(SecretItem::OpenRouterApiKey)
                .await
                .unwrap()
                .is_none()
        );
        let key = ensure_frame_key(&ks).await.unwrap();
        assert_eq!(key.expose().len(), 32);
        ks.delete(SecretItem::FrameKey).await.unwrap();
    }
}
