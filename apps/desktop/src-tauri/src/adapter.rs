//! Adapters from the platform's types to core's.
//!
//! Titles are mapped verbatim. The GNOME client already drops (and warns
//! about) malformed JSON from the extension, so no event reaches here for it,
//! and D-Bus strings are UTF-8, so there is no lossy-decode path in the
//! adapter either (`ShellFocus::title_from_bytes` stays unused).
//! A hidden focus never carries a title, whatever the platform sent.

use std::sync::Arc;

use tokio::sync::Mutex;
use worklens_core::BoxFuture;
use worklens_core::capture::CaptureError;
use worklens_core::capture::envelope::FrameKey;
use worklens_core::capture::policy::{CaptureTarget, CapturedImage, Capturer};
#[cfg(unix)]
use worklens_core::events::browser::BrowserKind;
use worklens_core::events::{self, ShellFocus};
#[cfg(unix)]
use worklens_core::pairing::{ExtensionMessage, PairingToken};
use worklens_core::secret::Secret;
use worklens_core::session::FrameKeySource;
use worklens_core::time::Millis;
use worklens_platform::{
    CaptureError as PlatformError, CaptureRequest, Platform, ensure_frame_key,
};

use crate::settings::SettingsHandle;

/// Maps a platform focus change; a hidden focus names no window, whatever
/// the platform sent.
pub fn shell_focus(e: &worklens_platform::FocusEvent) -> ShellFocus {
    ShellFocus {
        wm_class: e.wm_class.clone(),
        title: if e.hidden { None } else { e.title.clone() },
        window_id: e.window_id,
        hidden: e.hidden,
        hidden_reason: e.hidden_reason.map(hidden_reason),
        ts_ms: e.ts_ms,
    }
}

/// A window without a class is hidden like a hidden app.
pub fn hidden_reason(r: worklens_platform::HiddenReason) -> events::HiddenReason {
    use worklens_platform::HiddenReason as P;
    match r {
        P::OwnApp => events::HiddenReason::SelfApp,
        P::HiddenApp | P::NoClass => events::HiddenReason::HiddenApp,
    }
}

pub fn session_signal(s: worklens_platform::SessionSignal) -> events::SessionSignal {
    use events::SessionSignal as C;
    use worklens_platform::SessionSignal as P;
    match s {
        P::Locked => C::Locked,
        P::Unlocked => C::Unlocked,
        P::Idle => C::Idle,
        P::Active => C::Active,
        P::Sleep => C::Sleep,
        P::Wake => C::Wake,
    }
}

/// No window has the focus.
pub fn nothing_focused(ts_ms: Millis) -> ShellFocus {
    ShellFocus {
        wm_class: None,
        title: None,
        window_id: None,
        hidden: false,
        hidden_reason: None,
        ts_ms,
    }
}

/// Maps a browser host message; `None` (dropped) without a profile name or
/// with a missing or malformed token.
#[cfg(unix)]
pub fn extension_message(m: &worklens_platform::ipc::HostMessage) -> Option<ExtensionMessage> {
    use worklens_platform::ipc::BrowserEvent;
    let (profile, token, kind, url, title, ts_ms) = match &m.event {
        BrowserEvent::Focus(f) => (
            f.profile.as_ref()?,
            f.token.as_ref()?,
            BrowserKind::Focus,
            f.url.clone(),
            f.title.clone(),
            f.ts,
        ),
        BrowserEvent::Blur(b) => (
            b.profile.as_ref()?,
            b.token.as_ref()?,
            BrowserKind::Blur,
            None,
            None,
            b.ts,
        ),
    };
    let token = PairingToken::parse(token.expose()).ok()?;
    Some(ExtensionMessage {
        browser: Some(m.host.browser.clone()),
        profile: profile.clone(),
        token,
        kind,
        url,
        title,
        ts_ms,
    })
}

/// Captures through the platform with the settings current at each call.
pub struct PlatformCapturer {
    platform: Arc<dyn Platform>,
    settings: SettingsHandle,
}

impl PlatformCapturer {
    pub fn new(platform: Arc<dyn Platform>, settings: SettingsHandle) -> Self {
        Self { platform, settings }
    }
}

impl Capturer for PlatformCapturer {
    fn capture(&self, target: CaptureTarget) -> BoxFuture<'_, Result<CapturedImage, CaptureError>> {
        Box::pin(async move {
            let s = self.settings.get();
            let req = CaptureRequest::new(false, s.capture_scale_percent, s.capture_jpeg_quality)
                .map_err(|e| CaptureError::Capture(e.to_string()))?
                .for_window(target.window_id);
            match self.platform.capture_focused(req).await {
                Ok(f) => Ok(CapturedImage {
                    jpeg: f.jpeg,
                    captured_at_ms: f.captured_at_ms,
                    window_id: f.window_id,
                }),
                Err(PlatformError::NoFocus | PlatformError::Hidden) => {
                    Err(CaptureError::NotFocused)
                }
                Err(e) => Err(CaptureError::Capture(e.to_string())),
            }
        })
    }
}

/// The frame key from the keystore, created once: calls are serialised so
/// two first callers cannot each create a key, and the first success is
/// kept (later calls never touch the keystore).
pub struct KeystoreFrameKeys {
    platform: Arc<dyn Platform>,
    cache: Mutex<Option<Secret<[u8; 32]>>>,
}

impl KeystoreFrameKeys {
    pub fn new(platform: Arc<dyn Platform>) -> Self {
        Self {
            platform,
            cache: Mutex::new(None),
        }
    }
}

impl FrameKeySource for KeystoreFrameKeys {
    fn frame_key(&self) -> BoxFuture<'_, Option<FrameKey>> {
        Box::pin(async move {
            let mut cache = self.cache.lock().await;
            if let Some(secret) = cache.as_ref() {
                return Some(FrameKey::from_secret(secret));
            }
            match ensure_frame_key(self.platform.keystore()).await {
                Ok(secret) => {
                    let key = FrameKey::from_secret(&secret);
                    *cache = Some(secret);
                    Some(key)
                }
                Err(e) => {
                    tracing::warn!(error = %e, code = "frame_key_unavailable", "frame key unavailable");
                    None
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worklens_core::capture::envelope::{FrameAad, open, seal};
    use worklens_core::settings::AppSettings;
    use worklens_platform::{CapturedFrame, FocusEvent, HiddenReason, Keystore, SessionSignal};

    use crate::testing::FakePlatform;

    fn focus() -> FocusEvent {
        FocusEvent {
            wm_class: Some("firefox".into()),
            title: Some("Docs - Client A".into()),
            pid: Some(42),
            window_id: Some(17),
            hidden: false,
            hidden_reason: None,
            ts_ms: 1_700_000_000_123,
        }
    }

    #[test]
    fn shell_focus_maps_every_field() {
        let got = shell_focus(&focus());
        assert_eq!(
            got,
            ShellFocus {
                wm_class: Some("firefox".into()),
                title: Some("Docs - Client A".into()),
                window_id: Some(17),
                hidden: false,
                hidden_reason: None,
                ts_ms: 1_700_000_000_123,
            }
        );
    }

    #[test]
    fn hidden_focus_never_carries_a_title() {
        let e = FocusEvent {
            hidden: true,
            hidden_reason: Some(HiddenReason::OwnApp),
            ..focus()
        };
        let got = shell_focus(&e);
        assert!(got.hidden);
        assert_eq!(got.title, None);
        assert_eq!(got.hidden_reason, Some(events::HiddenReason::SelfApp));
        assert_eq!(got.ts_ms, 1_700_000_000_123);
    }

    #[test]
    fn hidden_reasons_map() {
        assert_eq!(
            hidden_reason(HiddenReason::OwnApp),
            events::HiddenReason::SelfApp
        );
        assert_eq!(
            hidden_reason(HiddenReason::HiddenApp),
            events::HiddenReason::HiddenApp
        );
        assert_eq!(
            hidden_reason(HiddenReason::NoClass),
            events::HiddenReason::HiddenApp
        );
    }

    #[test]
    fn session_signals_map_one_to_one() {
        use events::SessionSignal as C;
        let pairs = [
            (SessionSignal::Locked, C::Locked),
            (SessionSignal::Unlocked, C::Unlocked),
            (SessionSignal::Idle, C::Idle),
            (SessionSignal::Active, C::Active),
            (SessionSignal::Sleep, C::Sleep),
            (SessionSignal::Wake, C::Wake),
        ];
        for (from, to) in pairs {
            assert_eq!(session_signal(from), to);
        }
    }

    #[test]
    fn nothing_focused_is_all_none_and_visible() {
        assert_eq!(
            nothing_focused(9),
            ShellFocus {
                wm_class: None,
                title: None,
                window_id: None,
                hidden: false,
                hidden_reason: None,
                ts_ms: 9,
            }
        );
    }

    #[cfg(unix)]
    mod extension {
        use super::*;
        use worklens_core::browser_protocol::{Blur, Focus, WireToken};
        use worklens_core::events::browser::BrowserKind;
        use worklens_platform::ipc::{BrowserEvent, HostInfo, HostMessage};

        const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        fn host() -> HostInfo {
            HostInfo {
                host_version: "0.1.0".into(),
                protocol: 1,
                browser: "firefox".into(),
            }
        }

        fn focus_msg(profile: Option<&str>, token: Option<&str>) -> HostMessage {
            HostMessage {
                host: host(),
                event: BrowserEvent::Focus(Focus {
                    profile: profile.map(Into::into),
                    token: token.map(WireToken::new),
                    url: Some("https://example.com/a?q=1".into()),
                    title: Some("Example".into()),
                    ts: 1234,
                }),
            }
        }

        #[test]
        fn extension_message_drops_missing_profile_and_bad_token() {
            assert!(extension_message(&focus_msg(None, Some(TOKEN))).is_none());
            assert!(extension_message(&focus_msg(Some("Work"), None)).is_none());
            assert!(extension_message(&focus_msg(Some("Work"), Some("nothex"))).is_none());
            let blur = HostMessage {
                host: host(),
                event: BrowserEvent::Blur(Blur {
                    profile: Some("Work".into()),
                    token: Some(WireToken::new("short")),
                    ts: 1,
                }),
            };
            assert!(extension_message(&blur).is_none());
        }

        #[test]
        fn extension_message_maps_focus_and_blur() {
            let f = extension_message(&focus_msg(Some("Work"), Some(TOKEN))).expect("focus maps");
            assert_eq!(f.browser.as_deref(), Some("firefox"));
            assert_eq!(f.profile, "Work");
            // The mapped token is the wire token: observing it and the
            // parsed wire token reaches one allow-list row.
            let store = worklens_core::store::Store::open_in_memory().expect("store");
            worklens_core::pairing::observe(&store, "firefox", "Work", &f.token, 1)
                .expect("observe");
            let same = worklens_core::pairing::PairingToken::parse(TOKEN).expect("token");
            worklens_core::pairing::observe(&store, "firefox", "Other", &same, 2).expect("observe");
            let rows = worklens_core::pairing::pending(&store).expect("pending");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].name, "Work");
            assert_eq!(f.kind, BrowserKind::Focus);
            assert_eq!(f.url.as_deref(), Some("https://example.com/a?q=1"));
            assert_eq!(f.title.as_deref(), Some("Example"));
            assert_eq!(f.ts_ms, 1234);

            let blur = HostMessage {
                host: host(),
                event: BrowserEvent::Blur(Blur {
                    profile: Some("Work".into()),
                    token: Some(WireToken::new(TOKEN)),
                    ts: 99,
                }),
            };
            let b = extension_message(&blur).expect("blur maps");
            assert_eq!(b.kind, BrowserKind::Blur);
            assert_eq!((b.url, b.title, b.ts_ms), (None, None, 99));
            assert_eq!(b.browser.as_deref(), Some("firefox"));
            assert_eq!(b.profile, "Work");
        }
    }

    fn frame(window_id: Option<u64>) -> CapturedFrame {
        CapturedFrame {
            jpeg: vec![1, 2, 3],
            captured_at_ms: 5_000,
            window_id,
        }
    }

    #[tokio::test]
    async fn capturer_targets_the_window_with_current_settings() {
        let fake = Arc::new(FakePlatform::new());
        fake.push_capture(Ok(frame(Some(17))));
        let settings = SettingsHandle::new(AppSettings::default());
        let capturer = PlatformCapturer::new(fake.clone(), settings.clone());
        settings.replace(AppSettings {
            capture_scale_percent: 45,
            capture_jpeg_quality: 80,
            ..AppSettings::default()
        });
        let img = capturer
            .capture(CaptureTarget {
                window_id: Some(17),
                wm_class: Some("code".into()),
            })
            .await
            .expect("captured");
        assert_eq!(
            img,
            CapturedImage {
                jpeg: vec![1, 2, 3],
                captured_at_ms: 5_000,
                window_id: Some(17),
            }
        );
        let reqs = fake.capture_requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(
            (
                reqs[0].include_cursor,
                reqs[0].scale_percent,
                reqs[0].jpeg_quality,
                reqs[0].window_id
            ),
            (false, 45, 80, Some(17))
        );
    }

    #[tokio::test]
    async fn capturer_maps_no_focus_and_hidden_to_not_focused() {
        use worklens_platform::CaptureError as P;
        let fake = Arc::new(FakePlatform::new());
        let capturer =
            PlatformCapturer::new(fake.clone(), SettingsHandle::new(AppSettings::default()));
        let target = || CaptureTarget {
            window_id: Some(1),
            wm_class: None,
        };
        fake.push_capture(Err(P::NoFocus));
        fake.push_capture(Err(P::Hidden));
        fake.push_capture(Err(P::AccessDenied));
        assert_eq!(
            capturer.capture(target()).await,
            Err(CaptureError::NotFocused)
        );
        assert_eq!(
            capturer.capture(target()).await,
            Err(CaptureError::NotFocused)
        );
        assert_eq!(
            capturer.capture(target()).await,
            Err(CaptureError::Capture("access denied".into()))
        );
    }

    #[tokio::test]
    async fn concurrent_frame_key_requests_create_one_key() {
        let fake = Arc::new(FakePlatform::new());
        let keys = KeystoreFrameKeys::new(fake.clone());
        let (a, b) = tokio::join!(keys.frame_key(), keys.frame_key());
        let (a, b) = (a.expect("key a"), b.expect("key b"));
        assert_eq!(fake.counting_keystore().sets(), 1);
        let aad = FrameAad {
            frame_id: 1,
            event_id: 2,
            captured_at_ms: 3,
        };
        let sealed = seal(&a, &aad, b"same key").expect("seal");
        assert_eq!(open(&b, &aad, &sealed).expect("open"), b"same key");
        // A later call answers from the cache.
        assert!(keys.frame_key().await.is_some());
        assert_eq!(fake.counting_keystore().sets(), 1);
    }

    #[tokio::test]
    async fn a_keystore_error_gives_no_key_and_is_not_cached() {
        let fake = Arc::new(FakePlatform::new());
        fake.counting_keystore()
            .inner()
            .set(worklens_platform::SecretItem::FrameKey, b"short")
            .await
            .expect("seed");
        let keys = KeystoreFrameKeys::new(fake.clone());
        assert!(keys.frame_key().await.is_none());
        fake.counting_keystore()
            .inner()
            .delete(worklens_platform::SecretItem::FrameKey)
            .await
            .expect("delete");
        assert!(keys.frame_key().await.is_some());
    }
}
