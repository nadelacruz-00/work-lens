//! Session notices to conditions (the D3 table's "set" and "clear" columns
//! that come from the session).

use worklens_core::capture::CapScope;
use worklens_core::capture::CaptureError;
use worklens_core::capture::frames::FrameNotice;
use worklens_core::capture::policy::PauseReason;
use worklens_core::llm::error::LlmError;
use worklens_core::session::{SessionError, SummaryOutcome};

use crate::core::AppCore;
use crate::error::session_error_code;
use crate::notices::{Condition, NoticePayload};

/// Applies one drained session notice.
pub async fn map_frame_notice(core: &AppCore, n: &FrameNotice) {
    match n {
        FrameNotice::DiskFull => raise_disk_full(core).await,
        FrameNotice::Spilled { .. } => {
            // A write succeeded, so the disk is not full any more.
            if core.notices.is_active(Condition::DiskFull) {
                core.session.resume_capture(PauseReason::DiskFull).await;
                core.notices.clear(Condition::DiskFull);
            }
        }
        FrameNotice::FramesLost { .. } => {
            let now = core.zone.hhmm(core.clock.now_ms());
            core.notices.set(
                Condition::FramesLost,
                NoticePayload::FramesLost {
                    from: now.clone(),
                    to: now,
                    cause: "encryption",
                },
            );
        }
        FrameNotice::SummarisingStopped { error, .. } => match error {
            LlmError::Unauthorized => set_rejected(core).await,
            LlmError::NoCredits => set_no_credits(core),
            _ => {}
        },
        FrameNotice::Capture {
            error:
                CaptureError::CapReached {
                    scope: CapScope::Session,
                },
            ..
        } => {
            core.notices.set(Condition::CaptureCap, NoticePayload::None);
        }
        // Event caps are diagnostics; the rest is logged by the poll.
        FrameNotice::Capture { .. }
        | FrameNotice::BatchError { .. }
        | FrameNotice::FrameNotStored { .. } => {}
    }
}

/// A 401. Without a key the LLM handle answers 401 without sending
/// anything: the key is missing, not rejected, so the notice stays
/// "missing", capture stays paused as `key_missing`, and the `key_rejected`
/// pause core took for the 401 is lifted (uploads only fail the same way
/// until a key is saved, and capture is paused anyway).
async fn set_rejected(core: &AppCore) {
    if !core.llm.has_key() {
        core.session.pause_capture(PauseReason::KeyMissing).await;
        if core
            .session
            .status()
            .await
            .capture_paused
            .contains(&PauseReason::KeyRejected)
        {
            core.session.resume_capture(PauseReason::KeyRejected).await;
        }
        core.notices.set(
            Condition::ApiKey,
            NoticePayload::ApiKey { state: "missing" },
        );
        return;
    }
    core.notices.set(
        Condition::ApiKey,
        NoticePayload::ApiKey { state: "rejected" },
    );
}

/// A key test the server answered 401 to: the same state a real 401 send
/// leaves (the `ApiKey` notice, and capture paused as `key_rejected` when
/// there is a key to reject).
pub async fn key_rejected(core: &AppCore) {
    if core.llm.has_key() {
        core.session.pause_capture(PauseReason::KeyRejected).await;
    }
    set_rejected(core).await;
}

fn set_no_credits(core: &AppCore) {
    core.notices
        .set(Condition::CreditsExhausted, NoticePayload::None);
}

/// `FramesWaiting{count}` from `spilled_count()`.
pub async fn sync_frames_waiting(core: &AppCore) {
    match core.session.spilled_count().await {
        Ok(0) => {
            core.notices.clear(Condition::FramesWaiting);
        }
        Ok(count) => {
            core.notices.set(
                Condition::FramesWaiting,
                NoticePayload::FramesWaiting { count },
            );
        }
        Err(e) => tracing::warn!(code = session_error_code(&e), "spilled frames not counted"),
    }
}

/// A full disk: the notice, and capture pauses as `disk_full`.
pub async fn raise_disk_full(core: &AppCore) {
    core.session.pause_capture(PauseReason::DiskFull).await;
    core.notices.set(Condition::DiskFull, NoticePayload::None);
}

/// What a finished Stop says about the key and the credits: a 401 or 402
/// sets the condition, a draft proves the key and the credits work.
pub async fn on_stop_outcome(core: &AppCore, outcome: &Result<SummaryOutcome, SessionError>) {
    match outcome {
        Ok(SummaryOutcome::Failed(LlmError::Unauthorized)) => set_rejected(core).await,
        Ok(SummaryOutcome::Failed(LlmError::NoCredits)) => set_no_credits(core),
        Ok(SummaryOutcome::Drafted(_)) => clear_key_conditions(core).await,
        _ => {}
    }
}

/// Clears the key and credits conditions, whatever their payload, and
/// resumes every key-related pause the session still holds (rejected and
/// missing; the keystore, disk and spending pauses stay). S6b's Test key
/// and `sources::key_saved` call this too.
pub async fn clear_key_conditions(core: &AppCore) {
    let held = core.session.status().await.capture_paused;
    for reason in [PauseReason::KeyRejected, PauseReason::KeyMissing] {
        if held.contains(&reason) {
            core.session.resume_capture(reason).await;
        }
    }
    core.notices.clear(Condition::ApiKey);
    core.notices.clear(Condition::CreditsExhausted);
}

#[cfg(test)]
mod tests {
    use worklens_core::capture::CapScope;
    use worklens_core::capture::CaptureError;
    use worklens_core::capture::policy::PauseReason;
    use worklens_core::eod::drafts::StoredDraft;
    use worklens_core::eod::model::EodDraft;
    use worklens_core::llm::error::LlmError;
    use worklens_core::store::StoreError;

    use super::*;
    use crate::commands::session::start_session;
    use crate::notices::{Condition, NoticePayload};
    use crate::testing::{T0, TestCore};

    async fn paused(t: &TestCore) -> Vec<&'static str> {
        t.core.refresh_status().await.capture_paused
    }

    fn stopped(error: LlmError) -> FrameNotice {
        FrameNotice::SummarisingStopped { batch_id: 1, error }
    }

    #[tokio::test]
    async fn unauthorized_and_no_credits_set_their_conditions() {
        let t = TestCore::build();
        map_frame_notice(&t.core, &stopped(LlmError::Unauthorized)).await;
        assert_eq!(
            t.core.notices.payload(Condition::ApiKey),
            Some(NoticePayload::ApiKey { state: "rejected" })
        );
        assert!(!t.core.notices.is_active(Condition::CreditsExhausted));
        map_frame_notice(&t.core, &stopped(LlmError::NoCredits)).await;
        assert!(t.core.notices.is_active(Condition::CreditsExhausted));
        map_frame_notice(&t.core, &stopped(LlmError::Timeout)).await;

        // A Stop that fails the same way sets them too.
        let t = TestCore::build();
        on_stop_outcome(&t.core, &Ok(SummaryOutcome::Failed(LlmError::NoCredits))).await;
        assert!(t.core.notices.is_active(Condition::CreditsExhausted));
        on_stop_outcome(&t.core, &Ok(SummaryOutcome::Failed(LlmError::Unauthorized))).await;
        assert_eq!(
            t.core.notices.payload(Condition::ApiKey),
            Some(NoticePayload::ApiKey { state: "rejected" })
        );
        on_stop_outcome(&t.core, &Ok(SummaryOutcome::Failed(LlmError::Timeout))).await;
        on_stop_outcome(&t.core, &Ok(SummaryOutcome::NothingRecorded)).await;
        assert!(t.core.notices.is_active(Condition::ApiKey), "unchanged");
    }

    #[tokio::test]
    async fn a_401_without_a_key_stays_missing_and_adds_no_rejected_pause() {
        let rig = crate::testing::Rig::new();
        rig.parts.llm.set(None);
        let t = rig.launch().await;
        assert_eq!(paused(&t).await, vec!["key_missing"]);
        // The handle answers 401 without a key; core pauses `key_rejected`.
        t.core.session.pause_capture(PauseReason::KeyRejected).await;
        map_frame_notice(&t.core, &stopped(LlmError::Unauthorized)).await;
        assert_eq!(
            t.core.notices.payload(Condition::ApiKey),
            Some(NoticePayload::ApiKey { state: "missing" })
        );
        assert_eq!(paused(&t).await, vec!["key_missing"]);
        // A Stop failing the same way.
        on_stop_outcome(&t.core, &Ok(SummaryOutcome::Failed(LlmError::Unauthorized))).await;
        assert_eq!(
            t.core.notices.payload(Condition::ApiKey),
            Some(NoticePayload::ApiKey { state: "missing" })
        );
        assert_eq!(paused(&t).await, vec!["key_missing"]);
    }

    #[tokio::test]
    async fn drafted_stop_clears_key_conditions_and_resumes() {
        let t = TestCore::build();
        map_frame_notice(&t.core, &stopped(LlmError::Unauthorized)).await;
        map_frame_notice(&t.core, &stopped(LlmError::NoCredits)).await;
        t.core.session.pause_capture(PauseReason::KeyRejected).await;
        assert_eq!(paused(&t).await, vec!["key_rejected"]);
        let draft = StoredDraft {
            id: 7,
            day: t.core.zone.today(T0).day,
            created_at_ms: T0,
            draft: EodDraft::default(),
            model: None,
            finalized_at_ms: None,
            yesterday_ref: None,
        };
        on_stop_outcome(&t.core, &Ok(SummaryOutcome::Drafted(draft))).await;
        assert!(!t.core.notices.is_active(Condition::ApiKey));
        assert!(!t.core.notices.is_active(Condition::CreditsExhausted));
        assert!(paused(&t).await.is_empty(), "capture resumed");
    }

    #[tokio::test]
    async fn session_cap_sets_capture_cap_event_cap_does_not() {
        let t = TestCore::build();
        let cap = |scope| FrameNotice::Capture {
            event_id: 1,
            error: CaptureError::CapReached { scope },
        };
        map_frame_notice(&t.core, &cap(CapScope::Event)).await;
        assert!(!t.core.notices.is_active(Condition::CaptureCap));
        map_frame_notice(&t.core, &cap(CapScope::Session)).await;
        assert!(t.core.notices.is_active(Condition::CaptureCap));
    }

    #[tokio::test]
    async fn capture_cap_clears_on_next_start() {
        let t = TestCore::build();
        t.core
            .notices
            .set(Condition::CaptureCap, NoticePayload::None);
        start_session(&t.core).await.expect("start");
        assert!(!t.core.notices.is_active(Condition::CaptureCap));
    }

    #[tokio::test]
    async fn a_spill_after_disk_full_clears_it() {
        let t = TestCore::build();
        map_frame_notice(&t.core, &FrameNotice::DiskFull).await;
        assert!(t.core.notices.is_active(Condition::DiskFull));
        assert_eq!(paused(&t).await, vec!["disk_full"]);
        map_frame_notice(
            &t.core,
            &FrameNotice::Spilled {
                batch_id: 1,
                frames: 2,
            },
        )
        .await;
        assert!(!t.core.notices.is_active(Condition::DiskFull));
        assert!(paused(&t).await.is_empty(), "capture resumed");
    }

    #[tokio::test]
    async fn a_disk_full_session_error_pauses_capture_too() {
        let t = TestCore::build();
        let full = SessionError::Store(StoreError::Io(std::io::Error::from_raw_os_error(28)));
        t.core.session_error("test", &full).await;
        assert!(t.core.notices.is_active(Condition::DiskFull));
        assert_eq!(paused(&t).await, vec!["disk_full"]);
    }

    #[tokio::test]
    async fn frame_loss_to_encryption_names_now() {
        let t = TestCore::build();
        map_frame_notice(
            &t.core,
            &FrameNotice::FramesLost {
                batch_id: 1,
                frames: 3,
                reason: worklens_core::capture::frames::LossReason::KeyUnavailable,
            },
        )
        .await;
        assert_eq!(
            t.core.notices.payload(Condition::FramesLost),
            Some(NoticePayload::FramesLost {
                from: "08:00".into(),
                to: "08:00".into(),
                cause: "encryption"
            })
        );
    }

    #[tokio::test]
    async fn identical_set_is_not_re_emitted_and_seq_increases() {
        let t = TestCore::build();
        map_frame_notice(&t.core, &FrameNotice::DiskFull).await;
        map_frame_notice(&t.core, &FrameNotice::DiskFull).await;
        map_frame_notice(&t.core, &stopped(LlmError::NoCredits)).await;
        let seqs: Vec<(u64, Condition)> = t.sink.notices().iter().map(|n| (n.seq, n.id)).collect();
        assert_eq!(
            seqs,
            vec![(1, Condition::DiskFull), (2, Condition::CreditsExhausted)]
        );
    }

    #[tokio::test]
    async fn a_draft_resumes_every_held_key_pause_whatever_the_payload() {
        let t = TestCore::build();
        // Rejected, then overwritten by "missing": both pauses are held.
        t.core.session.pause_capture(PauseReason::KeyRejected).await;
        t.core.session.pause_capture(PauseReason::KeyMissing).await;
        t.core.session.pause_capture(PauseReason::DiskFull).await;
        t.core.notices.set(
            Condition::ApiKey,
            NoticePayload::ApiKey { state: "missing" },
        );
        let draft = StoredDraft {
            id: 7,
            day: t.core.zone.today(T0).day,
            created_at_ms: T0,
            draft: EodDraft::default(),
            model: None,
            finalized_at_ms: None,
            yesterday_ref: None,
        };
        on_stop_outcome(&t.core, &Ok(SummaryOutcome::Drafted(draft))).await;
        assert!(!t.core.notices.is_active(Condition::ApiKey));
        assert_eq!(
            paused(&t).await,
            vec!["disk_full"],
            "only the key pauses end"
        );
    }
}
