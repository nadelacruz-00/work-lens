//! The null platform: used on targets without a backend yet.

use crate::{
    BoxStream, Capabilities, CaptureError, CaptureRequest, CapturedFrame, Keystore, Platform,
    PlatformEvent, TrayAction, TrayState, UnavailableKeystore,
};
use worklens_core::BoxFuture;

/// A platform that can do nothing. The UI shows the Degraded state. It never
/// has events (no focus, session, liveness or `Link` events) or tray actions,
/// so its streams end immediately on every call, the first included, which
/// satisfies the single-consumer contract.
#[derive(Debug, Default)]
pub struct NullPlatform;

/// A stream that yields nothing and ends.
struct Empty<T>(std::marker::PhantomData<fn() -> T>);

impl<T> futures_core::Stream for Empty<T> {
    type Item = T;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<T>> {
        std::task::Poll::Ready(None)
    }
}

fn empty<T: Send + 'static>() -> BoxStream<'static, T> {
    Box::pin(Empty(std::marker::PhantomData))
}

impl Platform for NullPlatform {
    fn events(&self) -> BoxStream<'static, PlatformEvent> {
        empty()
    }

    fn capture_focused<'a>(
        &'a self,
        _req: CaptureRequest,
    ) -> BoxFuture<'a, Result<CapturedFrame, CaptureError>> {
        Box::pin(async { Err(CaptureError::ExtensionGone) })
    }

    fn pick_window<'a>(&'a self) -> BoxFuture<'a, Result<String, CaptureError>> {
        Box::pin(async { Err(CaptureError::ExtensionGone) })
    }

    fn keystore(&self) -> &dyn Keystore {
        &UnavailableKeystore
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn set_tray<'a>(&'a self, _state: &'a TrayState) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }

    fn tray_actions(&self) -> BoxStream<'static, TrayAction> {
        empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KeystoreError, SecretItem};
    use std::future::poll_fn;

    async fn next<T>(s: &mut BoxStream<'static, T>) -> Option<T> {
        poll_fn(|cx| s.as_mut().poll_next(cx)).await
    }

    #[tokio::test]
    async fn streams_end_immediately() {
        let mut ev = NullPlatform.events();
        assert!(next(&mut ev).await.is_none());
        let mut tray = NullPlatform.tray_actions();
        assert!(next(&mut tray).await.is_none());
    }

    #[tokio::test]
    async fn later_calls_also_return_ended_streams() {
        let p = NullPlatform;
        let _first = p.events();
        let mut second = p.events();
        assert!(next(&mut second).await.is_none());
        let _first = p.tray_actions();
        let mut second = p.tray_actions();
        assert!(next(&mut second).await.is_none());
    }

    #[tokio::test]
    async fn capture_and_pick_report_extension_gone() {
        let r = NullPlatform
            .capture_focused(CaptureRequest::default())
            .await;
        assert_eq!(r, Err(CaptureError::ExtensionGone));
        let r = NullPlatform
            .capture_focused(CaptureRequest::default().for_window(Some(7)))
            .await;
        assert_eq!(r, Err(CaptureError::ExtensionGone));
        assert_eq!(
            NullPlatform.pick_window().await,
            Err(CaptureError::ExtensionGone)
        );
    }

    #[tokio::test]
    async fn default_extension_settings_are_unsupported() {
        let unsupported = CaptureError::Backend("unsupported".into());
        assert_eq!(
            NullPlatform.extension_settings().await,
            Err(unsupported.clone())
        );
        assert_eq!(
            NullPlatform
                .set_extension_settings(&crate::ExtensionSettingsPatch::default())
                .await,
            Err(unsupported)
        );
    }

    #[tokio::test]
    async fn set_tray_is_never_delivered_and_keystore_unavailable() {
        assert!(
            !NullPlatform.set_tray(&TrayState::Degraded).await,
            "no tray: never delivered"
        );
        let err = NullPlatform
            .keystore()
            .get(SecretItem::FrameKey)
            .await
            .err()
            .unwrap();
        assert!(matches!(err, KeystoreError::Unavailable(_)));
    }

    #[tokio::test]
    async fn null_platform_relink_is_a_noop() {
        let p = NullPlatform;
        p.relink().await;
        let mut ev = p.events();
        assert!(next(&mut ev).await.is_none());
    }

    #[test]
    fn null_platform_reports_no_capabilities() {
        let caps = NullPlatform.capabilities();
        assert_eq!(
            caps,
            Capabilities {
                focus: false,
                capture: false,
                picker: false
            }
        );
    }
}
