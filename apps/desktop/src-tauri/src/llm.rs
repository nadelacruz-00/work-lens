//! The LLM client behind a swappable handle, and the batch sender that reads
//! the current settings on every send. Never logs the API key.

use std::sync::{Arc, Mutex, PoisonError, RwLock};

use worklens_core::BoxFuture;
use worklens_core::capture::frames::{BatchSender, OutgoingBatch, SummariseSender};
use worklens_core::llm::error::LlmError;
use worklens_core::llm::types::{LlmCompletion, LlmRequest};
use worklens_core::llm::{
    BatchFailure, KeyInfo, LlmClient, OpenRouterClient, RetryPolicy, Sleeper, SummariseReport,
};
use worklens_core::secret::Secret;
use worklens_core::time::Clock;
use worklens_platform::{Keystore, KeystoreError, SecretItem};

use crate::settings::SettingsHandle;

/// The current LLM client, replaceable while the app runs (the user saves or
/// removes the API key). Without a client every call answers
/// [`LlmError::Unauthorized`] and no request is made.
pub struct LlmHandle {
    client: RwLock<Option<Arc<dyn LlmClient>>>,
}

impl Default for LlmHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl LlmHandle {
    pub fn new() -> Self {
        Self {
            client: RwLock::new(None),
        }
    }

    pub fn set(&self, client: Option<Arc<dyn LlmClient>>) {
        *self.client.write().unwrap_or_else(PoisonError::into_inner) = client;
    }

    pub fn has_key(&self) -> bool {
        self.current().is_some()
    }

    /// The client, cloned out so no lock is held across an await.
    fn current(&self) -> Option<Arc<dyn LlmClient>> {
        self.client
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl LlmClient for LlmHandle {
    fn complete<'a>(
        &'a self,
        req: &'a LlmRequest,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>> {
        Box::pin(async move {
            match self.current() {
                Some(c) => c.complete(req).await,
                None => Err(LlmError::Unauthorized),
            }
        })
    }

    fn key_info<'a>(&'a self) -> BoxFuture<'a, Result<KeyInfo, LlmError>> {
        Box::pin(async move {
            match self.current() {
                Some(c) => c.key_info().await,
                None => Err(LlmError::Unauthorized),
            }
        })
    }
}

/// Builds the OpenRouter client from the keystore's API key; `None` when
/// there is none (or it is blank). A key that is not text is a backend error.
pub async fn client_from_keystore(
    ks: &dyn Keystore,
) -> Result<Option<Arc<dyn LlmClient>>, KeystoreError> {
    let Some(raw) = ks.get(SecretItem::OpenRouterApiKey).await? else {
        return Ok(None);
    };
    let key = std::str::from_utf8(raw.expose())
        .map_err(|_| KeystoreError::Backend("api key is not valid text".into()))?
        .trim()
        .to_owned();
    if key.is_empty() {
        return Ok(None);
    }
    let client = OpenRouterClient::with_default_base(Secret::new(key))
        .map_err(|_| KeystoreError::Backend("could not build the llm client".into()))?;
    Ok(Some(Arc::new(client)))
}

/// A [`BatchSender`] that builds its [`SummariseSender`] from the current
/// settings on every send.
pub struct SettingsSender {
    llm: Arc<LlmHandle>,
    settings: SettingsHandle,
    clock: Arc<dyn Clock>,
    sleeper: Arc<dyn Sleeper>,
    /// The one failed batch whose next send tries the fallback model first.
    fallback_for: Mutex<Option<i64>>,
}

impl SettingsSender {
    pub fn new(
        llm: Arc<LlmHandle>,
        settings: SettingsHandle,
        clock: Arc<dyn Clock>,
        sleeper: Arc<dyn Sleeper>,
    ) -> Self {
        Self {
            llm,
            settings,
            clock,
            sleeper,
            fallback_for: Mutex::new(None),
        }
    }

    fn armed(&self) -> std::sync::MutexGuard<'_, Option<i64>> {
        self.fallback_for
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The next send of batch `batch_id` (and only that batch) tries
    /// `fallback_models[0]` first, then the main model and the other
    /// fallbacks; arming another batch replaces this one. A no-op when no
    /// fallback is configured.
    pub fn use_fallback_for(&self, batch_id: i64) {
        *self.armed() = Some(batch_id);
    }

    /// Disarms [`Self::use_fallback_for`] (a retry that sent nothing, or a
    /// discarded batch, must not leave it for a later send).
    pub fn clear_fallback(&self) {
        *self.armed() = None;
    }

    /// Disarms it only when it is armed for `batch_id`.
    pub fn clear_fallback_for(&self, batch_id: i64) {
        let mut g = self.armed();
        if *g == Some(batch_id) {
            *g = None;
        }
    }

    /// Whether some batch's next send will try the fallback model first.
    pub fn fallback_armed(&self) -> bool {
        self.armed().is_some()
    }
}

impl BatchSender for SettingsSender {
    fn send(&self, batch: OutgoingBatch) -> BoxFuture<'_, SummariseReport> {
        Box::pin(async move {
            let s = self.settings.get();
            let (mut model, mut fallback_models) = (s.model, s.fallback_models);
            // Armed means "the next send of that batch that reaches the model": without a
            // key nothing is sent, so the flag is left for the user's retry.
            let batch_id = batch.batch_id;
            let armed = self.llm.has_key() && {
                let mut g = self.armed();
                (*g == Some(batch_id)).then(|| g.take()).is_some()
            };
            if armed && !fallback_models.is_empty() {
                let first = fallback_models.remove(0);
                fallback_models.insert(0, std::mem::replace(&mut model, first));
            }
            let sender = SummariseSender {
                client: self.llm.clone(),
                clock: self.clock.clone(),
                sleeper: self.sleeper.clone(),
                policy: RetryPolicy::default(),
                model,
                fallback_models,
                never_include: s.never_include,
            };
            let report = sender.send(batch).await;
            // A 401 means the model never judged the batch (the key was
            // refused): the fallback stays armed for the retry.
            if armed
                && matches!(
                    &report.result,
                    Err(BatchFailure::Stopped(LlmError::Unauthorized))
                )
            {
                self.use_fallback_for(batch_id);
            }
            report
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worklens_core::llm::FakeLlmClient;
    use worklens_core::llm::RecordingSleeper;
    use worklens_core::llm::error::LlmError;
    use worklens_core::llm::pass1_prompt::{BatchContext, Pass1Frame};
    use worklens_core::settings::AppSettings;
    use worklens_core::time::FakeClock;
    use worklens_platform::{MemoryKeystore, SecretItem};

    fn request() -> LlmRequest {
        LlmRequest {
            model: "m".into(),
            fallback_models: vec![],
            system_prompt: "s".into(),
            user_text: "u".into(),
            images: vec![],
            json_mode: false,
        }
    }

    #[tokio::test]
    async fn missing_key_answers_unauthorized_without_a_request() {
        let handle = LlmHandle::new();
        assert!(!handle.has_key());
        assert_eq!(
            handle.complete(&request()).await.map(|_| ()),
            Err(LlmError::Unauthorized)
        );
        assert_eq!(
            handle.key_info().await.map(|_| ()),
            Err(LlmError::Unauthorized)
        );

        let fake = Arc::new(FakeLlmClient::new());
        handle.set(Some(fake.clone()));
        assert!(handle.has_key());
        handle.set(None);
        assert!(!handle.has_key());
        assert_eq!(
            handle.complete(&request()).await.map(|_| ()),
            Err(LlmError::Unauthorized)
        );
        assert!(fake.requests().is_empty());
    }

    #[tokio::test]
    async fn a_set_client_receives_requests() {
        let handle = LlmHandle::new();
        let fake = Arc::new(FakeLlmClient::new());
        handle.set(Some(fake.clone()));
        let _ = handle.complete(&request()).await;
        assert_eq!(fake.requests().len(), 1);
    }

    #[tokio::test]
    async fn client_from_keystore_reads_the_api_key() {
        let ks = MemoryKeystore::new();
        assert!(client_from_keystore(&ks).await.expect("ok").is_none());
        ks.set(SecretItem::OpenRouterApiKey, b"  ")
            .await
            .expect("set");
        assert!(client_from_keystore(&ks).await.expect("ok").is_none());
        ks.set(SecretItem::OpenRouterApiKey, b"sk-or-test\n")
            .await
            .expect("set");
        assert!(client_from_keystore(&ks).await.expect("ok").is_some());
        let err = client_from_keystore(&worklens_platform::UnavailableKeystore)
            .await
            .err();
        assert!(matches!(err, Some(KeystoreError::Unavailable(_))));
    }

    fn batch() -> OutgoingBatch {
        OutgoingBatch {
            batch_id: 1,
            frames: vec![Pass1Frame {
                index: 0,
                captured_at_ms: 1_000,
                jpeg: vec![1, 2, 3],
                app: "code".into(),
                window: "w".into(),
            }],
            context: BatchContext {
                batch_number: 1,
                session_start_ms: 0,
                previous_titles: vec![],
            },
            batch_end_ms: 2_000,
        }
    }

    struct Rig {
        fake: Arc<FakeLlmClient>,
        settings: SettingsHandle,
        sender: SettingsSender,
    }

    fn rig(initial: AppSettings) -> Rig {
        let fake = Arc::new(FakeLlmClient::new());
        let llm = Arc::new(LlmHandle::new());
        llm.set(Some(fake.clone()));
        let settings = SettingsHandle::new(initial);
        let sender = SettingsSender::new(
            llm,
            settings.clone(),
            Arc::new(FakeClock::new(0)),
            Arc::new(RecordingSleeper::new()),
        );
        Rig {
            fake,
            settings,
            sender,
        }
    }

    #[tokio::test]
    async fn sender_uses_the_current_model_and_never_include() {
        let r = rig(AppSettings::default());
        r.settings.replace(AppSettings {
            model: "vendor/changed".into(),
            fallback_models: vec!["vendor/fb".into()],
            never_include: vec!["Project Zebra".into()],
            ..AppSettings::default()
        });
        let _ = r.sender.send(batch()).await;
        let reqs = r.fake.requests();
        assert!(!reqs.is_empty());
        assert_eq!(reqs[0].model, "vendor/changed");
        assert_eq!(reqs[0].fallback_models, vec!["vendor/fb".to_string()]);
        let text = format!("{}{}", reqs[0].system_prompt, reqs[0].user_text);
        assert!(text.contains("Project Zebra"));
    }

    #[tokio::test]
    async fn fallback_once_reorders_one_send() {
        let r = rig(AppSettings {
            model: "vendor/main".into(),
            fallback_models: vec!["vendor/fb1".into(), "vendor/fb2".into()],
            ..AppSettings::default()
        });
        r.sender.use_fallback_for(1);
        let _ = r.sender.send(batch()).await;
        let first = r.fake.requests()[0].clone();
        assert_eq!(first.model, "vendor/fb1");
        assert_eq!(
            first.fallback_models,
            vec!["vendor/main".to_string(), "vendor/fb2".to_string()]
        );
        let seen = r.fake.requests().len();
        let _ = r.sender.send(batch()).await;
        let second = r.fake.requests()[seen].clone();
        assert_eq!(second.model, "vendor/main");
        assert_eq!(
            second.fallback_models,
            vec!["vendor/fb1".to_string(), "vendor/fb2".to_string()]
        );
    }

    #[tokio::test]
    async fn fallback_once_without_fallbacks_changes_nothing() {
        let r = rig(AppSettings {
            model: "vendor/main".into(),
            ..AppSettings::default()
        });
        r.sender.use_fallback_for(1);
        let _ = r.sender.send(batch()).await;
        assert_eq!(r.fake.requests()[0].model, "vendor/main");
    }

    #[tokio::test]
    async fn fallback_stays_armed_for_a_send_without_a_key() {
        let fake = Arc::new(FakeLlmClient::new());
        let llm = Arc::new(LlmHandle::new());
        let settings = SettingsHandle::new(AppSettings {
            fallback_models: vec!["vendor/fb".into()],
            ..AppSettings::default()
        });
        let sender = SettingsSender::new(
            llm.clone(),
            settings,
            Arc::new(FakeClock::new(0)),
            Arc::new(RecordingSleeper::new()),
        );
        sender.use_fallback_for(1);
        let _ = sender.send(batch()).await;
        assert!(sender.fallback_armed(), "a no-key send does not consume it");
        llm.set(Some(fake.clone()));
        let _ = sender.send(batch()).await;
        assert_eq!(fake.requests()[0].model, "vendor/fb");
        assert!(
            !sender.fallback_armed(),
            "a send that reached the model does"
        );
    }

    #[tokio::test]
    async fn fallback_stays_armed_when_the_key_is_refused() {
        let r = rig(AppSettings {
            fallback_models: vec!["vendor/fb".into()],
            ..AppSettings::default()
        });
        r.fake.push_complete(Err(LlmError::Unauthorized));
        r.sender.use_fallback_for(1);
        let _ = r.sender.send(batch()).await;
        assert!(r.sender.fallback_armed(), "401 leaves it armed");
    }

    #[tokio::test]
    async fn fallback_is_armed_for_one_batch_only() {
        let r = rig(AppSettings {
            model: "vendor/main".into(),
            fallback_models: vec!["vendor/fb".into()],
            ..AppSettings::default()
        });
        r.sender.use_fallback_for(1);
        let mut other = batch();
        other.batch_id = 2;
        let _ = r.sender.send(other).await;
        assert_eq!(r.fake.requests()[0].model, "vendor/main", "another batch");
        assert!(r.sender.fallback_armed(), "still armed for batch 1");
        let seen = r.fake.requests().len();
        let _ = r.sender.send(batch()).await;
        assert_eq!(r.fake.requests()[seen].model, "vendor/fb");
        assert!(!r.sender.fallback_armed());

        r.sender.use_fallback_for(1);
        r.sender.use_fallback_for(2);
        let seen = r.fake.requests().len();
        let _ = r.sender.send(batch()).await;
        assert_eq!(
            r.fake.requests()[seen].model,
            "vendor/main",
            "re-armed for 2"
        );
        r.sender.clear_fallback_for(1);
        assert!(r.sender.fallback_armed(), "armed for 2 is untouched");
        r.sender.clear_fallback_for(2);
        assert!(!r.sender.fallback_armed());
    }
}
