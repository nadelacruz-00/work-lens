//! Launch checks and the timers behind the notices.

use std::sync::Arc;
use std::time::Duration;

use worklens_core::capture::frames::RetryScope;

use worklens_core::capture::policy::PauseReason;
use worklens_core::session::{FrameKeySource, LaunchRecovery, Phase};
use worklens_platform::{KeystoreError, SecretItem};

use crate::core::AppCore;
use crate::error::session_error_code;
use crate::llm::client_from_keystore;
use crate::notices::disk::PROBE_INTERVAL;
use crate::notices::map::{clear_key_conditions, sync_frames_waiting};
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
    core.refresh_status().await;
    sync_status_notices(core).await;
    sync_frames_waiting(core).await;
}

/// Conditions the session's own pauses imply.
///
/// Reads the live status, not a view someone read earlier: a poll that
/// raced a probe must not set `KeystoreLocked` again after it cleared.
pub async fn sync_status_notices(core: &AppCore) {
    let paused = core.session.status().await.capture_paused;
    if paused.contains(&PauseReason::KeystoreLocked) {
        core.notices
            .set(Condition::KeystoreLocked, NoticePayload::None);
    }
}

/// Reads the frame key now; whether the keystore is available (it answers
/// and capture's frame key can be had, read or created). Locked: the notice
/// and the pause. Back: the notice clears and capture resumes
/// (the key the locked time could not look for is checked again).
pub async fn probe_keystore_now(core: &AppCore) -> bool {
    let answer = match core.platform.keystore().get(SecretItem::FrameKey).await {
        // The keyring answers; available only when the frame key capture
        // uses can be had (read, or created and stored, the same path).
        Ok(_) => match core.frame_keys.frame_key().await {
            Some(_) => Ok(()),
            None => Err(None),
        },
        Err(e) => Err(Some(e)),
    };
    match answer {
        Ok(()) => {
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
        // A keyring that errors is as good as locked: shown, and probed
        // again every 30 s instead of being forgotten.
        Err(e) => {
            match e {
                Some(KeystoreError::Backend(_)) => {
                    tracing::warn!(
                        code = "keystore_backend_error",
                        "keystore backend error; treated as unavailable"
                    );
                }
                None => tracing::warn!(
                    code = "frame_key_unavailable",
                    "frame key unavailable; treated as locked"
                ),
                Some(_) => {}
            }
            core.session
                .pause_capture(PauseReason::KeystoreLocked)
                .await;
            core.notices
                .set(Condition::KeystoreLocked, NoticePayload::None);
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
        Err(e) => tracing::warn!(error = %e, code = "api_key_not_read", "API key not read"),
    }
}

/// The user saved a key: once it reaches the LLM handle, what the missing,
/// rejected or credits conditions paused resumes and they clear (nothing
/// changes when no client could be built).
pub async fn key_saved(core: &AppCore) {
    match client_from_keystore(core.platform.keystore()).await {
        Ok(Some(client)) => {
            core.llm.set(Some(client));
            clear_key_conditions(core).await;
        }
        // No client: the conditions and pauses stay as they are.
        Ok(None) => tracing::warn!(
            code = "key_missing_after_save",
            "key saved but the keystore has none"
        ),
        Err(e) => tracing::warn!(error = %e, code = "saved_key_not_read", "saved key not read"),
    }
}

/// Launch: whether the browser listener is bound. Without it browser
/// windows cannot be authorised (they stay `helper_offline`), which the
/// `BrowserLink` notice says.
pub fn browser_listener(core: &AppCore, bound: bool) {
    if bound {
        core.notices.clear(Condition::BrowserLink);
    } else {
        core.notices
            .set(Condition::BrowserLink, NoticePayload::None);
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

/// Every [`SPILL_RETRY_INTERVAL`] while `FramesWaiting` is active, no
/// Stop runs and there is a key: sends the failed batches again (`failed_permanent` waits for
/// the user's Retry).
pub async fn run_spill_retry(core: Arc<AppCore>) {
    while !core.is_quitting() {
        core.sleeper.sleep_ms(millis(SPILL_RETRY_INTERVAL)).await;
        // Without a key a send only answers 401: nothing to retry.
        if !core.notices.is_active(Condition::FramesWaiting)
            || core.cached_phase() == Phase::Summarizing
            || !core.llm.has_key()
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
    use worklens_core::capture::policy::PauseReason;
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
        // The bar's copy, rendered from copy.ts with the payload's range.
        let copy = include_str!("../../../src/copy.ts");
        let template = copy
            .lines()
            .find_map(|l| l.trim().strip_prefix("crash: \""))
            .and_then(|l| l.strip_suffix("\","))
            .expect("copy.ts has notices.conditions.frames_lost.crash");
        let rendered = template
            .replace("\\u2013", "\u{2013}")
            .replace("{from}", "10:12")
            .replace("{to}", "10:40");
        assert_eq!(
            rendered,
            "Frames from 10:12\u{2013}10:40 were lost; your events were kept"
        );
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

    #[tokio::test]
    async fn a_key_present_after_unlock_installs_the_client_and_stays_resumed() {
        let fake = Arc::new(FakePlatform::new());
        fake.counting_keystore().set_locked(true);
        fake.counting_keystore()
            .inner()
            .set(SecretItem::OpenRouterApiKey, b"sk-test-key")
            .await
            .expect("stored");
        let rig = Rig::with_platform(fake.clone());
        rig.parts.llm.set(None);
        let t = rig.launch().await;
        assert!(!t.core.llm.has_key(), "a locked keyring gave no key");
        tokio::spawn(run_keystore_probe(t.core.clone()));
        settle().await;
        fake.counting_keystore().set_locked(false);
        t.timer.advance_ms(30_000);
        assert!(eventually(|| !t.core.notices.is_active(Condition::KeystoreLocked)).await);
        assert!(
            eventually(|| t.core.llm.has_key()).await,
            "the key reached the handle"
        );
        assert!(!t.core.notices.is_active(Condition::ApiKey));
        assert!(paused(&t).await.is_empty(), "nothing left paused");
    }

    #[tokio::test]
    async fn a_backend_error_keeps_probing_every_thirty_seconds() {
        let fake = Arc::new(FakePlatform::new());
        fake.counting_keystore().set_broken(true);
        let t = Rig::with_platform(fake.clone()).launch().await;
        assert!(
            t.core.notices.is_active(Condition::KeystoreLocked),
            "an unreadable keyring is shown, not hidden"
        );
        assert_eq!(paused(&t).await, vec!["keystore_locked"]);
        tokio::spawn(run_keystore_probe(t.core.clone()));
        settle().await;
        let before = fake.counting_keystore().gets();
        t.timer.advance_ms(30_000);
        assert!(eventually(|| fake.counting_keystore().gets() > before).await);
        settle().await;
        assert!(t.core.notices.is_active(Condition::KeystoreLocked));
        fake.counting_keystore().set_broken(false);
        t.timer.advance_ms(30_000);
        assert!(eventually(|| !t.core.notices.is_active(Condition::KeystoreLocked)).await);
    }

    #[tokio::test]
    async fn the_keystore_probe_runs_only_while_locked_is_active() {
        let fake = Arc::new(FakePlatform::new());
        let t = Rig::with_platform(fake.clone()).launch().await;
        assert!(!t.core.notices.is_active(Condition::KeystoreLocked));
        tokio::spawn(run_keystore_probe(t.core.clone()));
        settle().await;
        let before = fake.counting_keystore().gets();
        for _ in 0..2 {
            t.timer.advance_ms(30_000);
            settle().await;
        }
        assert_eq!(fake.counting_keystore().gets(), before, "no probe");
        // Control: the same timer probes once the notice is on.
        t.core
            .notices
            .set(Condition::KeystoreLocked, NoticePayload::None);
        t.timer.advance_ms(30_000);
        assert!(eventually(|| fake.counting_keystore().gets() > before).await);
    }

    #[tokio::test]
    async fn the_spill_retry_waits_for_frames_waiting() {
        let (t, _dir) = spilled_launch([bad_json(), bad_json()]).await;
        for _ in 0..2 {
            t.llm.push_complete(Err(bad_json()));
        }
        t.core.notices.clear(Condition::FramesWaiting);
        tokio::spawn(run_spill_retry(t.core.clone()));
        settle().await;
        t.timer.advance_ms(600_000);
        settle().await;
        assert_eq!(t.llm.requests().len(), 2, "no notice, no retry");
        t.core.notices.set(
            Condition::FramesWaiting,
            NoticePayload::FramesWaiting { count: 1 },
        );
        t.timer.advance_ms(600_000);
        assert!(eventually(|| t.llm.requests().len() == 4).await, "control");
    }

    #[tokio::test]
    async fn the_spill_retry_leaves_the_spills_to_a_running_stop() {
        let (t, _dir) = spilled_launch([bad_json(), bad_json()]).await;
        for _ in 0..2 {
            t.llm.push_complete(Err(bad_json()));
        }
        let (id, _cancel) = t.core.begin_stop().expect("slot");
        t.core.refresh_status().await;
        assert_eq!(
            t.core.cached_phase(),
            worklens_core::session::Phase::Summarizing
        );
        tokio::spawn(run_spill_retry(t.core.clone()));
        settle().await;
        t.timer.advance_ms(600_000);
        settle().await;
        assert_eq!(t.llm.requests().len(), 2, "Stop owns the spills");
        t.core.end_stop(id);
        t.core.refresh_status().await;
        t.timer.advance_ms(600_000);
        assert!(eventually(|| t.llm.requests().len() == 4).await, "control");
    }

    #[tokio::test]
    async fn key_saved_installs_the_client_resumes_and_clears() {
        let fake = Arc::new(FakePlatform::new());
        let rig = Rig::with_platform(fake.clone());
        rig.parts.llm.set(None);
        let t = rig.launch().await;
        assert_eq!(paused(&t).await, vec!["key_missing"]);
        // A rejected key and no credits on top of the missing key.
        t.core.session.pause_capture(PauseReason::KeyRejected).await;
        t.core
            .notices
            .set(Condition::CreditsExhausted, NoticePayload::None);
        assert!(!t.core.llm.has_key());
        fake.counting_keystore()
            .inner()
            .set(SecretItem::OpenRouterApiKey, b"sk-test-key")
            .await
            .expect("stored");
        key_saved(&t.core).await;
        assert!(t.core.llm.has_key());
        assert!(paused(&t).await.is_empty(), "missing and rejected resumed");
        assert!(!t.core.notices.is_active(Condition::ApiKey));
        assert!(!t.core.notices.is_active(Condition::CreditsExhausted));
    }

    #[tokio::test]
    async fn key_saved_changes_nothing_until_a_client_is_installed() {
        let fake = Arc::new(FakePlatform::new());
        let rig = Rig::with_platform(fake.clone());
        rig.parts.llm.set(None);
        let t = rig.launch().await;
        assert_eq!(paused(&t).await, vec!["key_missing"]);
        // Nothing stored after all: still missing, still paused.
        key_saved(&t.core).await;
        assert!(!t.core.llm.has_key());
        assert_eq!(paused(&t).await, vec!["key_missing"]);
        assert_eq!(
            t.core.notices.payload(Condition::ApiKey),
            Some(NoticePayload::ApiKey { state: "missing" })
        );
        // A keyring that fails to answer: the same.
        fake.counting_keystore().set_broken(true);
        key_saved(&t.core).await;
        assert_eq!(paused(&t).await, vec!["key_missing"]);
        assert!(t.core.notices.is_active(Condition::ApiKey));
    }

    #[tokio::test]
    async fn a_keystore_that_reads_but_cannot_create_the_frame_key_stays_locked() {
        let fake = Arc::new(FakePlatform::new());
        fake.counting_keystore()
            .inner()
            .set(SecretItem::OpenRouterApiKey, b"sk-test-key")
            .await
            .expect("stored");
        // `get` answers (no frame key yet), but storing a new one fails.
        fake.counting_keystore().set_refuses_writes(true);
        let t = Rig::with_platform(fake.clone()).launch().await;
        assert!(
            t.core.notices.is_active(Condition::KeystoreLocked),
            "capture would have no frame key"
        );
        assert_eq!(paused(&t).await, vec!["keystore_locked"]);
        assert!(!probe_keystore_now(&t.core).await, "still no frame key");
        assert_eq!(paused(&t).await, vec!["keystore_locked"]);
        fake.counting_keystore().set_refuses_writes(false);
        assert!(probe_keystore_now(&t.core).await);
        assert!(!t.core.notices.is_active(Condition::KeystoreLocked));
        assert!(paused(&t).await.is_empty(), "resumed with a frame key");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn running_without_the_browser_listener_is_a_notice() {
        let data = tempfile::tempdir().expect("data dir");
        let storage = crate::startup::open_storage(None, Some(&data.path().join("worklens")))
            .expect("launch");
        assert!(storage.listener.is_none());
        let t = TestCore::build();
        browser_listener(&t.core, storage.listener.is_some());
        assert_eq!(
            t.core.notices.payload(Condition::BrowserLink),
            Some(NoticePayload::None)
        );
        browser_listener(&t.core, true);
        assert!(!t.core.notices.is_active(Condition::BrowserLink));
    }

    #[tokio::test]
    async fn the_spill_retry_waits_for_a_key() {
        let (t, _dir) = spilled_launch([bad_json(), bad_json()]).await;
        t.core.llm.set(None);
        tokio::spawn(run_spill_retry(t.core.clone()));
        settle().await;
        t.timer.advance_ms(600_000);
        settle().await;
        assert!(
            t.core.notices.is_active(Condition::FramesWaiting),
            "nothing was sent: the frames still wait"
        );
        assert!(
            !matches!(
                t.core.notices.payload(Condition::ApiKey),
                Some(NoticePayload::ApiKey { state: "rejected" })
            ),
            "no 401 from a send without a key"
        );
        assert!(paused(&t).await.iter().all(|r| *r != "key_rejected"));
    }

    #[tokio::test]
    async fn a_stale_status_cannot_set_locked_again_after_the_probe_cleared_it() {
        let fake = Arc::new(FakePlatform::new());
        fake.counting_keystore().set_locked(true);
        let t = Rig::with_platform(fake.clone()).launch().await;
        // The cache still shows the pause (a poll read it just before).
        assert!(
            t.core
                .cached_status()
                .capture_paused
                .contains(&"keystore_locked")
        );
        fake.counting_keystore().set_locked(false);
        assert!(probe_keystore_now(&t.core).await);
        assert!(!t.core.notices.is_active(Condition::KeystoreLocked));
        assert!(
            t.core
                .cached_status()
                .capture_paused
                .contains(&"keystore_locked"),
            "the cache is stale"
        );
        sync_status_notices(&t.core).await;
        assert!(
            !t.core.notices.is_active(Condition::KeystoreLocked),
            "the live status decides"
        );
    }
}
