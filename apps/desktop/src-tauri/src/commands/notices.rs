//! Notice commands: the snapshot, dismiss, the bar's one action, discard and
//! the fixed links.

use serde::Deserialize;
use worklens_core::capture::frames::RetryScope;
use worklens_core::telemetry::{AuditEvent, audit};

use crate::core::AppCore;
use crate::error::CommandError;
use crate::notices::disk::recheck_now;
use crate::notices::map::sync_frames_waiting;
use crate::notices::sources::probe_keystore_now;
use crate::notices::{Condition, NoticeSnapshot};

pub async fn get_notices(core: &AppCore) -> Result<NoticeSnapshot, CommandError> {
    Ok(core.notices.snapshot())
}

/// Only `FramesLost` can be dismissed; every other notice ends with its
/// cause.
pub async fn dismiss_notice(core: &AppCore, id: Condition) -> Result<(), CommandError> {
    match id {
        Condition::FramesLost => {
            core.notices.clear(id);
            Ok(())
        }
        _ => Err(CommandError::new("validation")),
    }
}

/// The notice bar's one action: probe the keystore, recheck the disk,
/// relink the extension, retry the waiting frames.
pub async fn notice_action(core: &AppCore, id: Condition) -> Result<(), CommandError> {
    match id {
        Condition::KeystoreLocked => {
            probe_keystore_now(core).await;
        }
        Condition::DiskFull => {
            if let Some(watch) = core.disk_watch() {
                recheck_now(core, watch).await;
            }
        }
        Condition::Extension => core.platform.relink().await,
        Condition::FramesWaiting => {
            core.session
                .retry_spilled(RetryScope::FailedAndPermanent)
                .await?;
            sync_frames_waiting(core).await;
        }
        _ => return Err(CommandError::new("validation")),
    }
    Ok(())
}

/// Discards the spilled frames; the batches dropped. A batch's armed
/// fallback goes with them.
pub async fn discard_spilled(core: &AppCore) -> Result<usize, CommandError> {
    core.sender.clear_fallback();
    let n = core.session.discard_spilled().await?;
    audit(&AuditEvent::DiscardFrames {
        batch_id: None,
        count: n,
    });
    sync_frames_waiting(core).await;
    Ok(n)
}

/// A link the webview may open. The URLs are compiled in; the webview
/// names one by id and cannot supply its own.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinkId {
    OpenrouterCredits,
    OpenrouterKeys,
    PrivacySettings,
}

/// The fixed URL of `id`.
pub fn link_url(id: LinkId) -> &'static str {
    match id {
        LinkId::OpenrouterCredits => "https://openrouter.ai/settings/credits",
        LinkId::OpenrouterKeys => "https://openrouter.ai/settings/keys",
        // System Settings > Privacy & Security > Accessibility.
        LinkId::PrivacySettings => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
    }
}

/// Opens `id`'s URL in the default browser.
pub async fn open_link(app: &tauri::AppHandle, id: LinkId) -> Result<(), CommandError> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(link_url(id), None::<&str>)
        .map_err(|e| {
            tracing::warn!(link = ?id, error = %e, code = "link_not_opened", "link not opened");
            CommandError::new("platform")
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use worklens_core::llm::error::LlmError;
    use worklens_core::store::Store;

    use super::*;
    use crate::notices::NoticePayload;
    use crate::notices::disk::DiskWatch;
    use crate::testing::{
        FakeDisk, FakePlatform, Rig, TestCore, eventually, record_one_frame_and_exit, settle,
    };

    const ALL: [Condition; 12] = [
        Condition::Picking,
        Condition::KeystoreLocked,
        Condition::DiskFull,
        Condition::Extension,
        Condition::HelperOutdated,
        Condition::BrowserLink,
        Condition::ApiKey,
        Condition::CreditsExhausted,
        Condition::SpendingCap,
        Condition::FramesWaiting,
        Condition::CaptureCap,
        Condition::FramesLost,
    ];

    #[tokio::test]
    async fn get_notices_returns_the_active_snapshot() {
        let t = TestCore::build();
        t.core
            .notices
            .set(Condition::CaptureCap, NoticePayload::None);
        let snap = get_notices(&t.core).await.expect("snapshot");
        assert_eq!(snap, t.core.notices.snapshot());
        assert_eq!(snap.active.len(), 1);
    }

    #[tokio::test]
    async fn only_frames_lost_is_dismissable() {
        let t = TestCore::build();
        for id in ALL {
            t.core.notices.set(id, NoticePayload::None);
        }
        for id in ALL {
            let result = dismiss_notice(&t.core, id).await;
            if id == Condition::FramesLost {
                result.expect("dismissed");
                assert!(!t.core.notices.is_active(id));
            } else {
                let err = result.expect_err("not dismissable");
                assert_eq!(err.code, "validation", "{id:?}");
                assert!(t.core.notices.is_active(id), "{id:?} stays");
            }
        }
    }

    #[tokio::test]
    async fn notice_actions_dispatch() {
        // Extension: relink.
        let t = TestCore::build();
        notice_action(&t.core, Condition::Extension)
            .await
            .expect("relink");
        assert_eq!(t.platform.relink_count(), 1);

        // KeystoreLocked: probes now.
        let fake = Arc::new(FakePlatform::new());
        fake.counting_keystore().set_locked(true);
        let t = Rig::with_platform(fake.clone()).launch().await;
        notice_action(&t.core, Condition::KeystoreLocked)
            .await
            .expect("probe");
        assert!(
            t.core.notices.is_active(Condition::KeystoreLocked),
            "still locked"
        );
        fake.counting_keystore().set_locked(false);
        notice_action(&t.core, Condition::KeystoreLocked)
            .await
            .expect("probe");
        assert!(!t.core.notices.is_active(Condition::KeystoreLocked));

        // DiskFull: rechecks now.
        let t = TestCore::build();
        let disk = FakeDisk::with_free(10);
        t.core.install_disk_watch(DiskWatch {
            probe: disk.clone(),
            dir: std::env::temp_dir().join("fake"),
        });
        crate::notices::map::map_frame_notice(
            &t.core,
            &worklens_core::capture::frames::FrameNotice::DiskFull,
        )
        .await;
        notice_action(&t.core, Condition::DiskFull)
            .await
            .expect("recheck");
        assert_eq!(disk.probes(), 1);
        assert!(t.core.notices.is_active(Condition::DiskFull));
        disk.set_free(crate::notices::disk::DISK_CLEAR_BYTES);
        notice_action(&t.core, Condition::DiskFull)
            .await
            .expect("recheck");
        assert!(!t.core.notices.is_active(Condition::DiskFull));

        // FramesWaiting: retries failed and permanent batches.
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("worklens.db");
        let fake = Arc::new(FakePlatform::new());
        record_one_frame_and_exit(&path, &fake).await;
        let rig = Rig::over(Store::open(&path).expect("store"), fake);
        for _ in 0..4 {
            rig.llm.push_complete(Err(LlmError::Refusal));
        }
        let t = rig.launch().await;
        assert!(eventually(|| t.llm.requests().len() == 2).await);
        settle().await;
        notice_action(&t.core, Condition::FramesWaiting)
            .await
            .expect("retry");
        assert!(
            eventually(|| t.llm.requests().len() == 4).await,
            "the permanent batch was sent again"
        );

        // Everything else has no action.
        for id in [
            Condition::Picking,
            Condition::HelperOutdated,
            Condition::BrowserLink,
            Condition::ApiKey,
            Condition::CreditsExhausted,
            Condition::SpendingCap,
            Condition::CaptureCap,
            Condition::FramesLost,
        ] {
            let err = notice_action(&t.core, id).await.expect_err("no action");
            assert_eq!(err.code, "validation", "{id:?}");
        }
    }

    #[tokio::test]
    async fn discard_spilled_returns_the_batches_and_clears_the_notice() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("worklens.db");
        let fake = Arc::new(FakePlatform::new());
        record_one_frame_and_exit(&path, &fake).await;
        let rig = Rig::over(Store::open(&path).expect("store"), fake);
        for _ in 0..2 {
            rig.llm.push_complete(Err(LlmError::BadJson("fake".into())));
        }
        let t = rig.launch().await;
        assert!(eventually(|| t.llm.requests().len() == 2).await);
        settle().await;
        assert!(t.core.notices.is_active(Condition::FramesWaiting));
        let audit = worklens_core::telemetry::testing::AuditCapture::start();
        assert_eq!(discard_spilled(&t.core).await.expect("discard"), 1);
        assert_eq!(audit.kinds(), ["discard_frames"]);
        assert_eq!(audit.lines()[0].fields["batch_id"], "None");
        assert!(!t.core.notices.is_active(Condition::FramesWaiting));
        assert_eq!(discard_spilled(&t.core).await.expect("again"), 0);
    }

    #[tokio::test]
    async fn discard_spilled_disarms_a_batch_fallback() {
        let t = TestCore::build();
        t.core.sender.use_fallback_for(7);
        discard_spilled(&t.core).await.expect("discard");
        assert!(!t.core.sender.fallback_armed());
    }

    #[test]
    fn open_link_accepts_only_known_ids() {
        for (json, id, url) in [
            (
                "\"openrouter_credits\"",
                LinkId::OpenrouterCredits,
                "https://openrouter.ai/settings/credits",
            ),
            (
                "\"openrouter_keys\"",
                LinkId::OpenrouterKeys,
                "https://openrouter.ai/settings/keys",
            ),
            (
                "\"privacy_settings\"",
                LinkId::PrivacySettings,
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
            ),
        ] {
            let parsed: LinkId = serde_json::from_str(json).expect("known id");
            assert_eq!(parsed, id);
            assert_eq!(link_url(parsed), url);
        }
        for bad in [
            "\"https://example.org\"",
            "\"OpenrouterCredits\"",
            "\"\"",
            "42",
            "null",
        ] {
            assert!(serde_json::from_str::<LinkId>(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn launch_installs_the_disk_watch_so_an_early_action_rechecks() {
        let disk = FakeDisk::with_free(crate::notices::disk::DISK_CLEAR_BYTES);
        let t = Rig::new()
            .launch_with_disk(Some(DiskWatch {
                probe: disk.clone(),
                dir: std::env::temp_dir().join("fake"),
            }))
            .await;
        crate::notices::map::map_frame_notice(
            &t.core,
            &worklens_core::capture::frames::FrameNotice::DiskFull,
        )
        .await;
        notice_action(&t.core, Condition::DiskFull)
            .await
            .expect("recheck");
        assert_eq!(disk.probes(), 1);
        assert!(!t.core.notices.is_active(Condition::DiskFull));
    }
}
