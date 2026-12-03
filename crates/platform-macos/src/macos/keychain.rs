//! The login Keychain as the WorkLens keystore: one generic password per
//! [`SecretItem`], service `com.nadelacruz.worklens`.

use security_framework::item::{ItemClass, ItemSearchOptions};
use security_framework::passwords;
use worklens_core::BoxFuture;
use worklens_core::secret::Secret;
use worklens_platform::{Keystore, KeystoreError, SecretItem};

const SERVICE: &str = "com.nadelacruz.worklens";

const ERR_ITEM_NOT_FOUND: i32 = -25300;
const ERR_INTERACTION_NOT_ALLOWED: i32 = -25308;
const ERR_AUTH_FAILED: i32 = -25293;
const ERR_USER_CANCELED: i32 = -128;

fn account(item: SecretItem) -> &'static str {
    match item {
        SecretItem::FrameKey => "frame-key",
        SecretItem::OpenRouterApiKey => "openrouter-api-key",
    }
}

fn map(e: &security_framework::base::Error) -> KeystoreError {
    match e.code() {
        ERR_INTERACTION_NOT_ALLOWED | ERR_AUTH_FAILED | ERR_USER_CANCELED => {
            KeystoreError::Unavailable("keychain locked or access denied".into())
        }
        code => KeystoreError::Backend(format!("keychain error {code}")),
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, KeystoreError> + Send + 'static,
) -> Result<T, KeystoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| KeystoreError::Backend("keychain task failed".into()))?
}

#[derive(Debug, Default)]
pub struct KeychainKeystore;

impl Keystore for KeychainKeystore {
    fn get(
        &self,
        item: SecretItem,
    ) -> BoxFuture<'_, Result<Option<Secret<Vec<u8>>>, KeystoreError>> {
        Box::pin(blocking(move || {
            match passwords::get_generic_password(SERVICE, account(item)) {
                Ok(v) => Ok(Some(Secret::new(v))),
                Err(e) if e.code() == ERR_ITEM_NOT_FOUND => Ok(None),
                Err(e) => Err(map(&e)),
            }
        }))
    }

    fn set<'a>(
        &'a self,
        item: SecretItem,
        value: &'a [u8],
    ) -> BoxFuture<'a, Result<(), KeystoreError>> {
        let value = Secret::new(value.to_vec());
        Box::pin(blocking(move || {
            passwords::set_generic_password(SERVICE, account(item), value.expose())
                .map_err(|e| map(&e))
        }))
    }

    fn delete(&self, item: SecretItem) -> BoxFuture<'_, Result<(), KeystoreError>> {
        Box::pin(blocking(move || {
            match passwords::delete_generic_password(SERVICE, account(item)) {
                Ok(()) => Ok(()),
                Err(e) if e.code() == ERR_ITEM_NOT_FOUND => Ok(()),
                Err(e) => Err(map(&e)),
            }
        }))
    }
}

/// Whether the Keychain answers, from item attributes only (no secret is
/// read, so no access prompt shows).
pub fn status() -> Result<(), String> {
    let found = ItemSearchOptions::new()
        .class(ItemClass::generic_password())
        .service(SERVICE)
        .load_attributes(true)
        .limit(1)
        .search();
    match found {
        Ok(_) => Ok(()),
        Err(e) if e.code() == ERR_ITEM_NOT_FOUND => Ok(()),
        Err(e) => Err(map(&e).to_string()),
    }
}
