//! Launch checks and the timers behind the notices.

use std::sync::Arc;
use std::time::Duration;

use worklens_core::capture::frames::RetryScope;
use worklens_core::capture::policy::PauseReason;
use worklens_core::session::{LaunchRecovery, Phase};
use worklens_platform::{KeystoreError, SecretItem};

use crate::core::AppCore;
use crate::error::session_error_code;
use crate::llm::client_from_keystore;
use crate::notices::disk::PROBE_INTERVAL;
use crate::notices::map::sync_frames_waiting;
use crate::notices::{Condition, NoticePayload};

/// How often failed spills are sent again while frames wait (the "network
/// return" trigger, without a network monitor).
pub const SPILL_RETRY_INTERVAL: Duration = Duration::from_secs(600);

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The launch checks: lost frames, keystore, API key, frames waiting.
pub async fn launch_checks(core: &AppCore, recovery: &LaunchRecovery) {
    if let Some(lost) = recovery.lost_frames {
        core.notices.set(
            Condition::FramesLost,
            NoticePayload::FramesLost {
                from: core.zone.hhmm(lost.from_ms),
                to: core.zone.hhmm(lost.to_ms),
                cause: "crash",
            },
        );
    }
    // A locked keyring says nothing about whether a key is stored.
    if probe_keystore_now(core).await {
        check_api_key(core).await;
    }
    let view = core.refresh_status().await;
    sync_status_notices(core, &view);
    sync_frames_waiting(core).await;
}

/// Conditions the session's own pauses imply.
pub fn sync_status_notices(core: &AppCore, view: &crate::ui::SessionView) {
    if view
        .capture_paused
        .contains(&PauseReason::KeystoreLocked.as_str())
    {
        core.notices
            .set(Condition::KeystoreLocked, NoticePayload::None);
    }
}

/// Reads the frame key now; whether the keystore is available. Locked:
/// the notice and the pause. Back: the notice clears and capture resumes
/// (the key the locked time could not look for is checked again).
pub async fn probe_keystore_now(core: &AppCore) -> bool {
    match core.platform.keystore().get(SecretItem::FrameKey).await {
        Ok(_) => {
            if core.notices.is_active(Condition::KeystoreLocked) {
                // Resume first, so the bar never says "fine" while capture is off.
                core.session
                    .resume_capture(PauseReason::KeystoreLocked)
                    .await;
                core.notices.clear(Condition::KeystoreLocked);
                tracing::info!("keystore available again: capture resumed");
                check_api_key(core).await;
            }
            true
        }
        Err(KeystoreError::Unavailable(_)) => {
            core.session
                .pause_capture(PauseReason::KeystoreLocked)
                .await;
            core.notices
                .set(Condition::KeystoreLocked, NoticePayload::None);
            false
        }
        Err(KeystoreError::Backend(_)) => {
            tracing::warn!("keystore backend error; state unchanged");
            false
        }
    }
}

/// No API key in the keystore: the notice and the pause; a key that is
/// there ends them (and reaches the LLM handle when it has none).
async fn check_api_key(core: &AppCore) {
    match client_from_keystore(core.platform.keystore()).await {
        Ok(Some(client)) => {
            if !core.llm.has_key() {
                core.llm.set(Some(client));
            }
            if core.notices.payload(Condition::ApiKey)
                == Some(NoticePayload::ApiKey { state: "missing" })
            {
                core.session.resume_capture(PauseReason::KeyMissing).await;
                core.notices.clear(Condition::ApiKey);
            }
        }
        Ok(None) => {
            core.session.pause_capture(PauseReason::KeyMissing).await;
            core.notices.set(
                Condition::ApiKey,
                NoticePayload::ApiKey { state: "missing" },
            );
        }
        Err(e) => tracing::warn!(error = %e, "API key not read"),
    }
}

/// Every 30 s while `KeystoreLocked` is active: [`probe_keystore_now`].
pub async fn run_keystore_probe(core: Arc<AppCore>) {
    while !core.is_quitting() {
        core.sleeper.sleep_ms(millis(PROBE_INTERVAL)).await;
        if core.notices.is_active(Condition::KeystoreLocked) {
            probe_keystore_now(&core).await;
        }
    }
}

/// Every [`SPILL_RETRY_INTERVAL`] while `FramesWaiting` is active and no
/// Stop runs: sends the failed batches again (`failed_permanent` waits for
/// the user's Retry).
pub async fn run_spill_retry(core: Arc<AppCore>) {
    while !core.is_quitting() {
        core.sleeper.sleep_ms(millis(SPILL_RETRY_INTERVAL)).await;
        if !core.notices.is_active(Condition::FramesWaiting)
            || core.cached_phase() == Phase::Summarizing
        {
            continue;
        }
        match core.session.retry_spilled(RetryScope::Failed).await {
            Ok(n) => tracing::info!(batches = n, "spilled batches retried"),
            Err(e) => tracing::warn!(code = session_error_code(&e), "spilled batches not retried"),
        }
        sync_frames_waiting(core.as_ref()).await;
    }
}

#[cfg(test)]
mod tests {
    use worklens_core::capture::frames::LostFrames;
    use worklens_core::llm::error::LlmError;
    use worklens_core::store::Store;
    use worklens_platform::{Keystore, SecretItem};

    use super::*;
    use crate::notices::{Condition, NoticePayload};
    use crate::testing::{
        FakePlatform, MIN, Rig, T0, TestCore, eventually, record_one_frame_and_exit, settle,
    };

    async fn paused(t: &TestCore) -> Vec<&'static str> {
        t.core.refresh_status().await.capture_paused
    }

    fn bad_json() -> LlmError {
        LlmError::BadJson("fake".into())
    }

    /// A relaunch over a database whose last run left one spilled frame;
    /// the retry at launch gets `answers` from the model (two `BadJson`
    /// leave the batch `failed`, two `Refusal` make it `failed_permanent`,
    /// and neither is retried inside the call).
    async fn spilled_launch(answers: [LlmError; 2]) -> (TestCore, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("worklens.db");
        let fake = Arc::new(FakePlatform::new());
        record_one_frame_and_exit(&path, &fake).await;
        let rig = Rig::over(Store::open(&path).expect("store"), fake);
        for e in answers {
            rig.llm.push_complete(Err(e));
        }
        let t = rig.launch().await;
        assert!(
            eventually(|| t.llm.requests().len() == 2).await,
            "the launch retry"
        );
        settle().await;
        (t, dir)
    }

    #[tokio::test]
    async fn keystore_locked_pauses_then_probe_clears_and_resumes() {
        let fake = Arc::new(FakePlatform::new());
        fake.counting_keystore().set_locked(true);
        let t = Rig::with_platform(fake.clone()).launch().await;
        assert!(t.core.notices.is_active(Condition::KeystoreLocked));
        assert_eq!(paused(&t).await, vec!["keystore_locked"]);
        assert!(
            !t.core.notices.is_active(Condition::ApiKey),
            "a locked keyring says nothing about the key"
        );

        tokio::spawn(run_keystore_probe(t.core.clone()));
        settle().await;
        t.timer.advance_ms(30_000);
        settle().await;
        assert!(
            t.core.notices.is_active(Condition::KeystoreLocked),
            "still locked at the first probe"
        );

        fake.counting_keystore().set_locked(false);
        t.timer.advance_ms(29_999);
        settle().await;
        assert!(t.core.notices.is_active(Condition::KeystoreLocked));
        t.timer.advance_ms(1);
        assert!(
            eventually(|| !t.core.notices.is_active(Condition::KeystoreLocked)).await,
            "the next probe clears it"
        );
        // Resumed; the key the locked launch could not look for is missing.
        assert_eq!(paused(&t).await, vec!["key_missing"]);
        assert_eq!(
            t.core.notices.payload(Condition::ApiKey),
            Some(NoticePayload::ApiKey { state: "missing" })
        );
    }

    #[tokio::test]
    async fn missing_api_key_pauses_capture_at_launch() {
        let t = Rig::new().launch().await;
        assert_eq!(
            t.core.notices.payload(Condition::ApiKey),
            Some(NoticePayload::ApiKey { state: "missing" })
        );
        assert_eq!(paused(&t).await, vec!["key_missing"]);
        assert!(!t.core.notices.is_active(Condition::KeystoreLocked));
    }

    #[tokio::test]
    async fn a_stored_key_is_not_missing() {
        let fake = Arc::new(FakePlatform::new());
        fake.counting_keystore()
            .inner()
            .set(SecretItem::OpenRouterApiKey, b"sk-test-key")
            .await
            .expect("stored");
        let t = Rig::with_platform(fake).launch().await;
        assert!(!t.core.notices.is_active(Condition::ApiKey));
        assert!(paused(&t).await.is_empty());
    }

    #[tokio::test]
    async fn lost_frames_at_launch_use_an_en_dash_range() {
        let t = TestCore::build();
        let recovery = LaunchRecovery {
            lost_frames: Some(LostFrames {
                from_ms: T0 + 132 * MIN,
                to_ms: T0 + 160 * MIN,
                frames: 4,
            }),
            ..LaunchRecovery::default()
        };
        launch_checks(&t.core, &recovery).await;
        assert_eq!(
            t.core.notices.payload(Condition::FramesLost),
            Some(NoticePayload::FramesLost {
                from: "10:12".into(),
                to: "10:40".into(),
                cause: "crash"
            })
        );
        let copy = include_str!("../../../src/copy.ts");
        assert!(copy.contains("\\u2013"), "the range joins with an en dash");
    }

    #[tokio::test]
    async fn no_lost_frames_no_notice() {
        let t = TestCore::build();
        launch_checks(&t.core, &LaunchRecovery::default()).await;
        assert!(!t.core.notices.is_active(Condition::FramesLost));
    }

    #[tokio::test]
    async fn frames_waiting_tracks_spilled_count() {
        let (t, _dir) = spilled_launch([bad_json(), bad_json()]).await;
        assert_eq!(
            t.core.notices.payload(Condition::FramesWaiting),
            Some(NoticePayload::FramesWaiting { count: 1 })
        );
        t.core.session.discard_spilled().await.expect("discard");
        crate::pumps::poll_once(&t.core).await;
        assert!(!t.core.notices.is_active(Condition::FramesWaiting));
    }

    #[tokio::test]
    async fn failed_spills_are_retried_every_ten_minutes_while_frames_wait() {
        let (t, _dir) = spilled_launch([bad_json(), bad_json()]).await;
        for _ in 0..4 {
            t.llm.push_complete(Err(bad_json()));
        }
        tokio::spawn(run_spill_retry(t.core.clone()));
        settle().await;
        t.timer.advance_ms(599_999);
        settle().await;
        assert_eq!(t.llm.requests().len(), 2);
        t.timer.advance_ms(1);
        assert!(eventually(|| t.llm.requests().len() == 4).await);
        settle().await;
        t.timer.advance_ms(600_000);
        assert!(eventually(|| t.llm.requests().len() == 6).await);
    }

    #[tokio::test]
    async fn permanent_failures_wait_for_the_users_retry() {
        let (t, _dir) = spilled_launch([LlmError::Refusal, LlmError::Refusal]).await;
        tokio::spawn(run_spill_retry(t.core.clone()));
        settle().await;
        t.timer.advance_ms(600_000);
        settle().await;
        assert_eq!(t.llm.requests().len(), 2, "failed_permanent is not retried");
        assert!(t.core.notices.is_active(Condition::FramesWaiting));
    }
}
