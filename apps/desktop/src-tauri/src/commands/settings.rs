//! Settings commands: the OpenRouter key and models, and the capture
//! settings. The API key goes to the keystore and nowhere else: it is never
//! returned, logged or stored in the settings row (SECRETS D8).

use serde::{Deserialize, Serialize};
use worklens_core::llm::LlmClient;
use worklens_core::llm::error::LlmError;
use worklens_core::telemetry::{AuditEvent, audit};
use worklens_platform::{CaptureError, ExtensionSettingsPatch, SecretItem};

use crate::core::AppCore;
use crate::error::CommandError;
use crate::notices::map::{clear_key_conditions, key_rejected};
use crate::notices::sources::key_saved;

const IDLE_RANGE: std::ops::RangeInclusive<u32> = 1..=30;

/// The OpenRouter section. Never carries the key.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterView {
    pub has_key: bool,
    pub key_verified: bool,
    pub model: String,
    pub fallback_models: Vec<String>,
}

/// The result of "Test key".
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum KeyTest {
    Works {
        usage_usd: f64,
        limit_usd: Option<f64>,
    },
    Rejected,
    Unreachable,
}

/// The Capture section. `idle_minutes` is `None` when the GNOME extension
/// (its source of truth) is unavailable.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSettingsView {
    pub scale: u32,
    pub quality: u32,
    pub period_s: u32,
    pub idle_minutes: Option<u32>,
}

pub(crate) fn openrouter_view(core: &AppCore) -> OpenRouterView {
    let s = core.settings.get();
    OpenRouterView {
        has_key: core.llm.has_key(),
        key_verified: s.key_verified,
        model: s.model,
        fallback_models: s.fallback_models,
    }
}

pub async fn get_openrouter(core: &AppCore) -> Result<OpenRouterView, CommandError> {
    Ok(openrouter_view(core))
}

/// Saves the (trimmed) key to the keystore; only a successful write installs
/// the client and clears what a missing or rejected key paused.
pub async fn set_api_key(core: &AppCore, key: String) -> Result<OpenRouterView, CommandError> {
    let key = key.trim();
    if key.is_empty() {
        return Err(CommandError::validation("Paste your OpenRouter key"));
    }
    core.platform
        .keystore()
        .set(SecretItem::OpenRouterApiKey, key.as_bytes())
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, code = "api_key_not_saved", "api key not saved");
            CommandError::new("keystore")
        })?;
    // The client is installed first: a settings write that fails must not
    // leave the saved key unused.
    key_saved(core).await;
    if let Err(e) = core.save_settings(|s| s.key_verified = false).await {
        tracing::warn!(code = e.code, "key_verified not reset");
    }
    tracing::info!("api key saved");
    audit(&AuditEvent::ChangeApiKey);
    Ok(openrouter_view(core))
}

/// Asks OpenRouter about the key. Only a 401 is "rejected"; any other
/// failure (offline, 5xx, 429) says nothing about the key.
pub async fn test_key(core: &AppCore) -> Result<KeyTest, CommandError> {
    match core.llm.key_info().await {
        Ok(info) => {
            core.save_settings(|s| s.key_verified = true).await?;
            clear_key_conditions(core).await;
            Ok(KeyTest::Works {
                usage_usd: info.usage_usd,
                limit_usd: info.limit_usd,
            })
        }
        Err(LlmError::Unauthorized) => {
            core.save_settings(|s| s.key_verified = false).await?;
            key_rejected(core).await;
            Ok(KeyTest::Rejected)
        }
        Err(e) => {
            tracing::info!(
                code = crate::error::llm_error_code(&e),
                "key test unreachable"
            );
            Ok(KeyTest::Unreachable)
        }
    }
}

pub async fn set_models(
    core: &AppCore,
    model: String,
    fallback_models: Vec<String>,
) -> Result<OpenRouterView, CommandError> {
    let model = model.trim().to_owned();
    let before = core.settings.get();
    let fallbacks: Vec<String> = fallback_models
        .iter()
        .map(|m| m.trim())
        .filter(|m| !m.is_empty())
        .map(str::to_owned)
        .collect();
    core.save_settings(|s| {
        s.model = model.clone();
        s.fallback_models = fallbacks.clone();
    })
    .await?;
    if before.model != model || before.fallback_models != fallbacks {
        audit(&AuditEvent::ChangeModel {
            model,
            fallback_models: fallbacks,
        });
    }
    Ok(openrouter_view(core))
}

pub async fn get_capture_settings(core: &AppCore) -> Result<CaptureSettingsView, CommandError> {
    let s = core.settings.get();
    let idle_minutes = match core.platform.extension_settings().await {
        Ok(e) => Some(e.idle_threshold_minutes),
        Err(e) => {
            tracing::debug!(error = %e, "idle threshold unavailable");
            None
        }
    };
    Ok(CaptureSettingsView {
        scale: s.capture_scale_percent,
        quality: s.capture_jpeg_quality,
        period_s: s.capture_period_s,
        idle_minutes,
    })
}

/// Validates and stores scale, quality and cadence (the cadence applies from
/// the next Start) and sends a changed idle threshold to the extension. When
/// that write fails the other settings are already saved: the error is
/// `platform`.
pub async fn set_capture_settings(
    core: &AppCore,
    v: CaptureSettingsView,
) -> Result<CaptureSettingsView, CommandError> {
    if v.idle_minutes.is_some_and(|m| !IDLE_RANGE.contains(&m)) {
        return Err(CommandError::validation("1 to 30 minutes"));
    }
    let saved = core
        .save_settings(|s| {
            s.capture_scale_percent = v.scale;
            s.capture_jpeg_quality = v.quality;
            s.capture_period_s = v.period_s;
        })
        .await?;
    core.session
        .set_capture_period_ms(u64::from(saved.capture_period_s) * 1000)
        .await;
    let current = core
        .platform
        .extension_settings()
        .await
        .ok()
        .map(|e| e.idle_threshold_minutes);
    if let Some(minutes) = v.idle_minutes.filter(|m| Some(*m) != current) {
        core.platform
            .set_extension_settings(&ExtensionSettingsPatch {
                hidden_apps: None,
                idle_threshold_minutes: Some(minutes),
            })
            .await
            .map_err(|e: CaptureError| {
                tracing::warn!(error = %e, code = "idle_threshold_not_written", "idle threshold not written");
                CommandError::new("platform")
            })?;
    }
    get_capture_settings(core).await
}

#[cfg(test)]
mod tests {
    use worklens_core::capture::policy::PauseReason;
    use worklens_core::llm::KeyInfo;
    use worklens_platform::{ExtensionSettings, Keystore};

    use super::*;
    use crate::notices::{Condition, NoticePayload};
    use crate::testing::{T0, TestCore, WHITE_JPEG, eventually, settle};

    fn info(usage: f64, limit: Option<f64>) -> KeyInfo {
        KeyInfo {
            label: None,
            usage_usd: usage,
            limit_usd: limit,
            is_free_tier: false,
        }
    }

    /// A core whose key was rejected: capture paused, the notice up.
    async fn rejected_core() -> TestCore {
        let t = TestCore::build();
        t.core.session.pause_capture(PauseReason::KeyRejected).await;
        t.core.session.pause_capture(PauseReason::KeyMissing).await;
        t.core.notices.set(
            Condition::ApiKey,
            NoticePayload::ApiKey { state: "rejected" },
        );
        t.core
            .notices
            .set(Condition::CreditsExhausted, NoticePayload::None);
        t
    }

    async fn paused(t: &TestCore) -> Vec<PauseReason> {
        t.core
            .session
            .status()
            .await
            .capture_paused
            .into_iter()
            .collect()
    }

    #[tokio::test]
    async fn test_key_works_with_and_without_limit_and_resumes_capture() {
        let t = rejected_core().await;
        t.llm.push_key_info(Ok(info(1.234, Some(10.0))));
        t.llm.push_key_info(Ok(info(0.5, None)));
        assert_eq!(
            test_key(&t.core).await.expect("test"),
            KeyTest::Works {
                usage_usd: 1.234,
                limit_usd: Some(10.0)
            }
        );
        assert!(paused(&t).await.is_empty(), "capture resumed");
        assert!(!t.core.notices.is_active(Condition::ApiKey));
        assert!(!t.core.notices.is_active(Condition::CreditsExhausted));
        assert!(get_openrouter(&t.core).await.expect("view").key_verified);
        assert_eq!(
            test_key(&t.core).await.expect("test"),
            KeyTest::Works {
                usage_usd: 0.5,
                limit_usd: None
            }
        );
        let json = serde_json::to_value(KeyTest::Works {
            usage_usd: 1.0,
            limit_usd: None,
        })
        .expect("json");
        assert_eq!(json["result"], "works");
        assert!(json.get("usageUsd").is_some(), "{json}");
    }

    #[tokio::test]
    async fn test_key_rejected_on_401() {
        let t = TestCore::build();
        assert!(paused(&t).await.is_empty());
        t.core
            .save_settings(|s| s.key_verified = true)
            .await
            .expect("save");
        t.llm.push_key_info(Err(LlmError::Unauthorized));
        assert_eq!(test_key(&t.core).await.expect("test"), KeyTest::Rejected);
        assert!(!get_openrouter(&t.core).await.expect("view").key_verified);
        // The state a real 401 send leaves.
        assert_eq!(
            t.core.notices.payload(Condition::ApiKey),
            Some(NoticePayload::ApiKey { state: "rejected" })
        );
        assert_eq!(paused(&t).await, [PauseReason::KeyRejected]);
    }

    #[tokio::test]
    async fn test_key_without_a_key_stays_missing() {
        let t = TestCore::build();
        t.core.llm.set(None);
        assert_eq!(test_key(&t.core).await.expect("test"), KeyTest::Rejected);
        assert_eq!(
            t.core.notices.payload(Condition::ApiKey),
            Some(NoticePayload::ApiKey { state: "missing" })
        );
        assert_eq!(paused(&t).await, [PauseReason::KeyMissing]);
    }

    #[tokio::test]
    async fn the_key_installs_even_when_the_settings_write_fails() {
        let t = rejected_core().await;
        t.core.llm.set(None);
        // Settings that no longer validate make every settings write fail.
        t.core
            .settings
            .replace(worklens_core::settings::AppSettings {
                capture_scale_percent: 1,
                ..t.core.settings.get()
            });
        let view = set_api_key(&t.core, "sk-or-example".into())
            .await
            .expect("the key is saved");
        assert!(view.has_key, "client installed");
        assert!(paused(&t).await.is_empty(), "capture resumed");
    }

    #[tokio::test]
    async fn test_key_network_error_is_unreachable_not_rejected() {
        let t = rejected_core().await;
        t.llm.push_key_info(Err(LlmError::Server(503)));
        t.llm
            .push_key_info(Err(LlmError::Network("offline".into())));
        for _ in 0..2 {
            assert_eq!(test_key(&t.core).await.expect("test"), KeyTest::Unreachable);
        }
        let held = paused(&t).await;
        assert!(held.contains(&PauseReason::KeyRejected), "{held:?}");
        assert!(held.contains(&PauseReason::KeyMissing), "{held:?}");
        assert!(t.core.notices.is_active(Condition::ApiKey), "notices stay");
        assert!(!get_openrouter(&t.core).await.expect("view").key_verified);
    }

    #[tokio::test]
    async fn set_api_key_saves_to_the_keystore_and_never_returns_it() {
        let t = rejected_core().await;
        t.core.llm.set(None);
        let secret = "sk-or-v1-example-secret";
        assert_eq!(
            set_api_key(&t.core, "   ".into()).await,
            Err(CommandError::validation("Paste your OpenRouter key"))
        );
        let view = set_api_key(&t.core, format!("  {secret}\n"))
            .await
            .expect("saved");
        assert!(view.has_key);
        assert!(!view.key_verified);
        let json = serde_json::to_string(&view).expect("json");
        assert!(!json.contains(secret), "{json}");
        assert!(!json.to_lowercase().contains("apikey"), "{json}");
        let stored = t
            .platform
            .counting_keystore()
            .get(SecretItem::OpenRouterApiKey)
            .await
            .expect("get")
            .expect("stored");
        assert_eq!(stored.expose().as_slice(), secret.as_bytes(), "trimmed");
        assert!(paused(&t).await.is_empty(), "capture resumed");
        assert!(!t.core.notices.is_active(Condition::ApiKey));
        let row = serde_json::to_string(&t.core.settings.get()).expect("settings");
        assert!(!row.contains(secret));
    }

    #[tokio::test]
    async fn keystore_locked_key_save_reports_keystore() {
        let t = rejected_core().await;
        t.platform.counting_keystore().set_locked(true);
        let err = set_api_key(&t.core, "sk-or-example".into())
            .await
            .expect_err("locked");
        assert_eq!(err.code, "keystore");
        let held = paused(&t).await;
        assert!(held.contains(&PauseReason::KeyRejected), "{held:?}");
        assert!(t.core.notices.is_active(Condition::ApiKey), "untouched");
        assert!(t.core.notices.is_active(Condition::CreditsExhausted));
    }

    #[tokio::test]
    async fn saving_a_key_writes_one_audit_line_without_the_key() {
        use worklens_core::telemetry::testing::AuditCapture;
        let t = TestCore::build();
        let audit = AuditCapture::start();
        set_api_key(&t.core, "sk-or-audit-secret".into())
            .await
            .expect("saved");
        assert_eq!(audit.kinds(), ["change_api_key"]);
        let text = format!("{:?}", audit.lines());
        assert!(!text.contains("audit-secret"));
        let _ = set_api_key(&t.core, "  ".into()).await;
        assert_eq!(audit.kinds().len(), 1, "a refused key is not audited");
    }

    #[tokio::test]
    async fn the_model_audit_fires_on_a_model_or_fallback_change_and_carries_both() {
        use worklens_core::telemetry::testing::AuditCapture;
        let t = TestCore::build();
        let audit = AuditCapture::start();
        set_models(&t.core, "vendor/a".into(), vec!["vendor/f1".into()])
            .await
            .expect("saved");
        assert_eq!(audit.kinds(), ["change_model"]);
        assert_eq!(audit.lines()[0].fields["model"], "vendor/a");
        assert_eq!(audit.lines()[0].fields["fallback_models"], "vendor/f1");
        // Nothing changed (whitespace aside): no line.
        set_models(&t.core, " vendor/a ".into(), vec![" vendor/f1 ".into()])
            .await
            .expect("same");
        assert_eq!(audit.kinds().len(), 1);
        // Only the fallbacks changed.
        set_models(
            &t.core,
            "vendor/a".into(),
            vec!["vendor/f1".into(), "vendor/f2".into()],
        )
        .await
        .expect("fallbacks");
        let lines = audit.lines();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].fields["model"], "vendor/a");
        assert_eq!(lines[1].fields["fallback_models"], "vendor/f1,vendor/f2");
    }

    #[tokio::test]
    async fn models_are_trimmed_and_validated() {
        let t = TestCore::build();
        let v = set_models(
            &t.core,
            " vendor/main ".into(),
            vec![" vendor/fb ".into(), "  ".into()],
        )
        .await
        .expect("saved");
        assert_eq!(
            (v.model.as_str(), v.fallback_models),
            ("vendor/main", vec!["vendor/fb".to_string()])
        );
        assert_eq!(
            set_models(&t.core, "  ".into(), vec![]).await,
            Err(CommandError::validation("Name a model"))
        );
        assert_eq!(
            set_models(&t.core, "vendor/main".into(), vec!["x".repeat(201)]).await,
            Err(CommandError::validation("200 characters per model at most"))
        );
        assert_eq!(
            set_models(
                &t.core,
                "vendor/main".into(),
                (0..6).map(|i| format!("v/m{i}")).collect()
            )
            .await,
            Err(CommandError::validation("5 fallback models at most"))
        );
        assert_eq!(t.core.settings.get().model, "vendor/main", "unchanged");
    }

    fn view(scale: u32, quality: u32, period_s: u32, idle: Option<u32>) -> CaptureSettingsView {
        CaptureSettingsView {
            scale,
            quality,
            period_s,
            idle_minutes: idle,
        }
    }

    #[tokio::test]
    async fn capture_settings_validate_and_apply_next_start() {
        let t = TestCore::build();
        for (bad, msg) in [
            (view(5, 70, 60, None), "10 to 100 percent"),
            (view(60, 99, 60, None), "30 to 95"),
            (view(60, 70, 10, None), "30 to 300 seconds"),
            (view(60, 70, 60, Some(31)), "1 to 30 minutes"),
        ] {
            assert_eq!(
                set_capture_settings(&t.core, bad).await,
                Err(CommandError::validation(msg))
            );
        }
        assert_eq!(t.core.settings.get().capture_scale_percent, 60, "unchanged");
        assert!(t.platform.settings_patches().is_empty());

        let saved = set_capture_settings(&t.core, view(40, 80, 120, None))
            .await
            .expect("saved");
        assert_eq!((saved.scale, saved.quality, saved.period_s), (40, 80, 120));
        let s = t.core.settings.get();
        assert_eq!(
            (
                s.capture_scale_percent,
                s.capture_jpeg_quality,
                s.capture_period_s
            ),
            (40, 80, 120)
        );
        // The cadence handed to the session is used from the next start
        // (core `capture_period_set_*` tests pin that behaviour).
        assert!(t.platform.settings_patches().is_empty(), "no idle given");
    }

    /// A recording focused on a window, capture results queued.
    async fn focused(t: &TestCore) {
        use worklens_platform::{CapturedFrame, FocusEvent, PlatformEvent};
        for i in 0..4 {
            t.platform.push_capture(Ok(CapturedFrame {
                jpeg: WHITE_JPEG.to_vec(),
                captured_at_ms: T0 + 1_500 + i,
                window_id: Some(17),
            }));
        }
        let focus = PlatformEvent::Focus(FocusEvent {
            wm_class: Some("code".into()),
            title: Some("main.rs".into()),
            pid: None,
            window_id: Some(17),
            hidden: false,
            hidden_reason: None,
            ts_ms: T0,
        });
        crate::pumps::run_platform_events(
            t.core.clone(),
            Box::pin(futures_util::stream::iter(vec![focus])),
        )
        .await;
        settle().await;
    }

    #[tokio::test]
    async fn a_saved_cadence_is_used_by_the_next_recording() {
        let t = TestCore::build();
        set_capture_settings(&t.core, view(60, 70, 120, None))
            .await
            .expect("saved");
        crate::commands::session::start_session(&t.core)
            .await
            .expect("start");
        focused(&t).await;
        t.timer.advance_ms(1_500);
        assert!(eventually(|| t.platform.capture_requests().len() == 1).await);
        t.timer.advance_ms(90_000);
        settle().await;
        assert_eq!(t.platform.capture_requests().len(), 1, "not at 60 s");
        t.timer.advance_ms(31_000);
        assert!(eventually(|| t.platform.capture_requests().len() == 2).await);
    }

    #[tokio::test]
    async fn a_running_recording_keeps_its_cadence() {
        let t = TestCore::build();
        crate::commands::session::start_session(&t.core)
            .await
            .expect("start");
        focused(&t).await;
        set_capture_settings(&t.core, view(60, 70, 300, None))
            .await
            .expect("saved");
        t.timer.advance_ms(1_500);
        assert!(eventually(|| t.platform.capture_requests().len() == 1).await);
        t.timer.advance_ms(61_000);
        assert!(
            eventually(|| t.platform.capture_requests().len() == 2).await,
            "still every 60 s"
        );
    }

    #[tokio::test]
    async fn an_unchanged_idle_threshold_is_not_written() {
        let t = TestCore::build();
        set_capture_settings(&t.core, view(60, 70, 60, Some(5)))
            .await
            .expect("saved");
        assert!(t.platform.settings_patches().is_empty());
        set_capture_settings(&t.core, view(60, 70, 60, Some(6)))
            .await
            .expect("saved");
        assert_eq!(t.platform.settings_patches().len(), 1);
    }

    #[tokio::test]
    async fn a_failed_idle_write_leaves_the_other_settings_saved() {
        let t = TestCore::build();
        t.platform.set_settings_writes_fail(true);
        let err = set_capture_settings(&t.core, view(40, 70, 90, Some(9)))
            .await
            .expect_err("extension write fails");
        assert_eq!(err.code, "platform");
        let s = t.core.settings.get();
        assert_eq!((s.capture_scale_percent, s.capture_period_s), (40, 90));
        assert_eq!(
            t.platform.extension_settings_now().idle_threshold_minutes,
            5
        );
    }

    #[tokio::test]
    async fn idle_threshold_goes_to_the_extension() {
        let t = TestCore::build();
        t.platform.set_extension_settings_now(ExtensionSettings {
            hidden_apps: vec!["org.example.App".into()],
            idle_threshold_minutes: 5,
        });
        assert_eq!(
            get_capture_settings(&t.core)
                .await
                .expect("view")
                .idle_minutes,
            Some(5)
        );
        let saved = set_capture_settings(&t.core, view(60, 70, 60, Some(12)))
            .await
            .expect("saved");
        assert_eq!(saved.idle_minutes, Some(12));
        let ext = t.platform.extension_settings_now();
        assert_eq!(ext.idle_threshold_minutes, 12);
        assert_eq!(ext.hidden_apps, ["org.example.App"], "only the idle field");

        t.platform
            .set_settings_error(Some(CaptureError::Backend("unsupported".into())));
        assert_eq!(
            get_capture_settings(&t.core)
                .await
                .expect("view")
                .idle_minutes,
            None,
            "extension unavailable"
        );
    }
}
