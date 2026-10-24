//! Extension messages through the pairing allow-list (S5 Task 1): only an
//! approved profile's events are stored or reach the gate, and only for
//! windows of the browser family it paired from.

use super::*;
use crate::pairing::{ExtensionMessage, PairingToken, TokenStatus};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

fn ext(browser: &str, token: &str, kind: BrowserKind, ts: Millis) -> ExtensionMessage {
    ExtensionMessage {
        browser: Some(browser.into()),
        profile: "Work".into(),
        token: PairingToken::parse(token).unwrap(),
        kind,
        url: Some("https://example.test/doc?secret=1".into()),
        title: (kind == BrowserKind::Focus).then(|| "Docs".to_string()),
        ts_ms: ts,
    }
}

async fn recording() -> Harness {
    let h = harness();
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    h
}

/// Pair `token` from `browser` (it asks while idle) and approve it.
async fn paired(h: &Harness, browser: &str, token: &str) -> i64 {
    h.session
        .on_extension(ext(browser, token, BrowserKind::Blur, h.now()))
        .await
        .unwrap();
    let id = h
        .session
        .pending_profiles()
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.browser == browser)
        .expect("asking to pair")
        .id;
    assert!(h.session.approve_profile(id).await.unwrap());
    id
}

async fn browser_rows(h: &Harness) -> usize {
    h.rows()
        .await
        .iter()
        .filter(|r| r.source == "browser")
        .count()
}

/// A Firefox "Docs" focus at T0 answered by `msg` (dated T0 + 150 ms) at
/// T0 + 200 ms, then the wait deadline: returns the outcome and the shell
/// row's (hidden, hidden_reason).
async fn firefox_docs_with(
    h: &Harness,
    msg: impl FnOnce(Millis) -> ExtensionMessage,
) -> (Option<BrowserOutcome>, (bool, Option<String>)) {
    h.focus(firefox("Docs", 2, T0)).await;
    h.advance(200).await;
    let out = h.session.on_extension(msg(T0 + 150)).await.unwrap();
    h.advance(300).await;
    let shell = h.shell_rows().await;
    let row = shell.last().expect("the firefox row").clone();
    (out, (row.hidden, row.hidden_reason))
}

#[tokio::test]
async fn an_unknown_profile_asks_to_pair_and_is_neither_stored_nor_allowed() {
    let h = recording().await;
    let (out, row) =
        firefox_docs_with(&h, |ts| ext("firefox", TOKEN, BrowserKind::Focus, ts)).await;
    assert_eq!(
        out,
        Some(BrowserOutcome::PairingRequest {
            profile: "Work".into()
        })
    );
    assert_eq!(row, (true, Some("no_work_signal".into())));
    assert_eq!(browser_rows(&h).await, 0);
    let pending = h.session.pending_profiles().await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (
            pending[0].browser.as_str(),
            pending[0].name.as_str(),
            pending[0].status
        ),
        ("firefox", "Work", TokenStatus::Pending)
    );
    h.advance(2 * MIN).await;
    assert_eq!(h.capturer.calls(), 0);
    h.assert_privacy().await;
}

#[tokio::test]
async fn an_approved_profile_is_stored_and_allows_its_browsers_window() {
    let h = harness();
    paired(&h, "firefox", TOKEN).await;
    assert!(h.session.pending_profiles().await.unwrap().is_empty());
    assert_eq!(h.session.approved_profiles().await.unwrap().len(), 1);
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    let (out, row) =
        firefox_docs_with(&h, |ts| ext("firefox", TOKEN, BrowserKind::Focus, ts)).await;
    assert!(
        matches!(out, Some(BrowserOutcome::Stored { for_gate: true, .. })),
        "{out:?}"
    );
    assert_eq!(row, (false, None));
    assert_eq!(browser_rows(&h).await, 1);
    h.advance(1_500).await;
    assert_eq!(h.capturer.calls(), 1);
}

#[tokio::test]
async fn an_approved_profile_cannot_allow_a_window_of_another_browser_family() {
    let h = harness();
    paired(&h, "chromium", TOKEN).await;
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    // The same token reported from Firefox: stored, but it is no work signal
    // for the Firefox window.
    let (out, row) =
        firefox_docs_with(&h, |ts| ext("firefox", TOKEN, BrowserKind::Focus, ts)).await;
    assert!(
        matches!(out, Some(BrowserOutcome::Stored { .. })),
        "{out:?}"
    );
    assert_eq!(row, (true, Some("no_work_signal".into())));
    h.advance(2 * MIN).await;
    assert_eq!(h.capturer.calls(), 0);
    h.assert_privacy().await;
}

#[tokio::test]
async fn revoked_and_ignored_profiles_are_dropped() {
    let h = harness();
    let id = paired(&h, "firefox", TOKEN).await;
    assert!(h.session.revoke_profile(id).await.unwrap());
    assert!(h.session.approved_profiles().await.unwrap().is_empty());
    h.session
        .on_extension(ext("firefox", OTHER, BrowserKind::Blur, h.now()))
        .await
        .unwrap();
    let other = h.session.pending_profiles().await.unwrap()[0].id;
    assert!(h.session.ignore_profile(other).await.unwrap());
    assert!(h.session.pending_profiles().await.unwrap().is_empty());
    let ignored = h.session.ignored_profiles().await.unwrap();
    assert_eq!(ignored.iter().map(|p| p.id).collect::<Vec<_>>(), [other]);

    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    for token in [TOKEN, OTHER] {
        let out = h
            .session
            .on_extension(ext("firefox", token, BrowserKind::Focus, h.now()))
            .await
            .unwrap();
        assert_eq!(out, None, "dropped, not asking to pair");
    }
    assert_eq!(browser_rows(&h).await, 0);
    assert!(h.session.pending_profiles().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_renamed_profile_keeps_its_approval_and_events_carry_the_new_name() {
    let h = harness();
    let id = paired(&h, "firefox", TOKEN).await;
    assert!(h.session.rename_profile(id, "Client A").await.unwrap());
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    h.session
        .on_extension(ext("firefox", TOKEN, BrowserKind::Focus, h.now()))
        .await
        .unwrap();
    assert_eq!(
        h.text("SELECT profile FROM events WHERE source = 'browser'")
            .await
            .as_deref(),
        Some("Client A")
    );
}
