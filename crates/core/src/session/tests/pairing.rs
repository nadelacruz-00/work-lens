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
async fn an_approved_profiles_message_from_another_browser_family_is_dropped() {
    #[derive(Clone, Default)]
    struct Buf(Arc<StdMutex<Vec<u8>>>);
    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let buf = Buf::default();
    let writer = buf.clone();
    // The test runs on one thread (current-thread runtime).
    let _logs = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    );

    let h = harness();
    paired(&h, "chromium", TOKEN).await;
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    // The same token reported from Firefox (a name unique to this test: the
    // warn-once set is per process): dropped — nothing stored, the gate
    // never sees it, so the Firefox window gets no work signal.
    let firefox = "firefox-s5-round2";
    let (out, row) = firefox_docs_with(&h, |ts| ext(firefox, TOKEN, BrowserKind::Focus, ts)).await;
    let wrong = Some(BrowserOutcome::WrongBrowser {
        profile: "Work".into(),
    });
    assert_eq!(out, wrong);
    assert_eq!(row, (true, Some("no_work_signal".into())));
    let blur = h
        .session
        .on_extension(ext(firefox, TOKEN, BrowserKind::Blur, h.now()))
        .await
        .unwrap();
    assert_eq!(blur, wrong);
    assert_eq!(browser_rows(&h).await, 0, "zero new rows");
    h.advance(2 * MIN).await;
    assert_eq!(h.capturer.calls(), 0);
    h.assert_privacy().await;
    let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert_eq!(
        out.lines()
            .filter(|l| l.contains("cannot authorise windows"))
            .count(),
        1,
        "warned once: {out}"
    );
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
async fn a_renamed_profile_must_pair_again_under_its_new_name() {
    let h = harness();
    let id = paired(&h, "firefox", TOKEN).await;
    assert!(h.session.rename_profile(id).await.unwrap());
    assert!(h.session.approved_profiles().await.unwrap().is_empty());
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    let mut msg = ext("firefox", TOKEN, BrowserKind::Focus, h.now());
    msg.profile = "Client A".into();
    let out = h.session.on_extension(msg).await.unwrap();
    assert_eq!(
        out,
        Some(BrowserOutcome::PairingRequest {
            profile: "Client A".into()
        })
    );
    assert_eq!(browser_rows(&h).await, 0);
    let pending = h.session.pending_profiles().await.unwrap();
    assert_eq!(
        pending.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Client A"]
    );
}

#[derive(Debug, Clone, Copy)]
enum Drop {
    Revoke,
    Rename,
}

/// Revoke and rename, mid-recording, end the profile's open browser row at
/// that instant and forget its buffered events: an earlier focus event can
/// no longer authorise a window.
#[tokio::test]
async fn revoking_or_renaming_ends_the_open_row_and_forgets_buffered_events() {
    for how in [Drop::Revoke, Drop::Rename] {
        let h = harness();
        let id = paired(&h, "firefox", TOKEN).await;
        h.session.start().await.unwrap();
        h.session.set_helper_connected(true).await.unwrap();
        let e = h.now();
        h.session
            .on_extension(ext("firefox", TOKEN, BrowserKind::Focus, e))
            .await
            .unwrap();
        h.advance(20).await;
        let at = h.now();
        let changed = match how {
            Drop::Revoke => h.session.revoke_profile(id).await.unwrap(),
            Drop::Rename => h.session.rename_profile(id).await.unwrap(),
        };
        assert!(changed, "{how:?}");
        // The window the event named gains focus 20 ms later: within skew.
        h.focus(firefox("Docs", 2, at)).await;
        h.advance(1_000).await;
        let rows = h.rows().await;
        let browser = rows.iter().find(|r| r.source == "browser").unwrap();
        assert_eq!(browser.ended_at, Some(at), "{how:?}: ended at the {how:?}");
        let shell = h.shell_rows().await;
        let row = shell.last().unwrap();
        assert_eq!(
            (row.hidden, row.hidden_reason.as_deref()),
            (true, Some("no_work_signal")),
            "{how:?}: the buffered event no longer authorises"
        );
        h.advance(2 * MIN).await;
        assert_eq!(h.capturer.calls(), 0, "{how:?}");
        h.assert_privacy().await;
    }
}

/// I2: after Start a work tab that already has the focus gets no work signal
/// from the extension's earlier event (the replayed shell focus is dated at
/// Start). S6 calls `IpcListener::request_resync()` right after
/// `Session::start`/`resume`: the extension re-reports its current tab,
/// freshly dated, within the gate's wait, and that answer allows the window.
#[tokio::test]
async fn after_start_a_focused_work_tab_needs_the_resync_answer() {
    for resync in [false, true] {
        let h = harness();
        paired(&h, "firefox", TOKEN).await;
        h.session.set_helper_connected(true).await.unwrap();
        // Reading the doc before pressing Start: the extension reported it then.
        h.focus(firefox("Docs", 2, h.now())).await;
        h.session
            .on_extension(ext("firefox", TOKEN, BrowserKind::Focus, h.now()))
            .await
            .unwrap();
        h.advance(10_000).await;
        h.session.start().await.unwrap();
        h.advance(150).await;
        if resync {
            // The resync answer: the same tab, dated now.
            let out = h
                .session
                .on_extension(ext("firefox", TOKEN, BrowserKind::Focus, h.now()))
                .await
                .unwrap();
            assert!(
                matches!(out, Some(BrowserOutcome::Stored { for_gate: true, .. })),
                "{out:?}"
            );
        }
        h.advance(2_000).await;
        let shell = h.shell_rows().await;
        let row = shell.last().expect("the replayed firefox row");
        let want = if resync {
            (false, None)
        } else {
            (true, Some("no_work_signal"))
        };
        assert_eq!(
            (row.hidden, row.hidden_reason.as_deref()),
            want,
            "resync={resync}"
        );
        assert_eq!(h.capturer.calls() > 0, resync, "resync={resync}");
        h.assert_privacy().await;
    }
}

/// I2, app restart: recording while no host is connected denies the focused
/// browser window as `helper_offline`. When a host connects
/// (`set_helper_connected(true)`, from the listener's `Connected`) the focus
/// is checked again, dated now, and the host's own resync (sent on every
/// connect) brings the fresh answer: S6 calls nothing extra.
#[tokio::test]
async fn a_host_connecting_rechecks_a_window_denied_as_helper_offline() {
    let h = harness();
    paired(&h, "firefox", TOKEN).await;
    h.session.start().await.unwrap();
    h.focus(firefox("Docs", 2, h.now())).await;
    h.advance(1_000).await;
    let shell = h.shell_rows().await;
    assert_eq!(
        shell.last().map(|r| r.hidden_reason.as_deref()),
        Some(Some("helper_offline"))
    );
    h.advance(3_000).await;
    h.session.set_helper_connected(true).await.unwrap();
    h.advance(40).await;
    h.session
        .on_extension(ext("firefox", TOKEN, BrowserKind::Focus, h.now()))
        .await
        .unwrap();
    h.advance(2_000).await;
    let shell = h.shell_rows().await;
    let row = shell.last().unwrap();
    assert_eq!((row.hidden, row.hidden_reason.as_deref()), (false, None));
    assert!(h.capturer.calls() >= 1);
    // A second connect while one is live changes nothing.
    let rows = h.shell_rows().await.len();
    h.session.set_helper_connected(true).await.unwrap();
    h.advance(2_000).await;
    assert_eq!(h.shell_rows().await.len(), rows);
    h.assert_privacy().await;
}

/// Ruling (S5 follow-up): after Reset pairing the extension's new token asks
/// to pair under the same name; approving it supersedes the old profile like
/// a revoke: the old row is revoked, its open browser row ends at that
/// instant, the gate forgets its events, and its token is refused after.
#[tokio::test]
async fn approving_a_reset_profile_supersedes_and_revokes_the_old_token() {
    let h = harness();
    let old = paired(&h, "firefox", TOKEN).await;
    h.session.set_helper_connected(true).await.unwrap();
    h.session.start().await.unwrap();
    h.session
        .on_extension(ext("firefox", TOKEN, BrowserKind::Focus, h.now()))
        .await
        .unwrap();
    assert_eq!(browser_rows(&h).await, 1);
    h.advance(50).await;
    // The new token after Reset pairing: a pairing request.
    let out = h
        .session
        .on_extension(ext("firefox", OTHER, BrowserKind::Focus, h.now()))
        .await
        .unwrap();
    assert_eq!(
        out,
        Some(BrowserOutcome::PairingRequest {
            profile: "Work".into()
        })
    );
    let new = h.session.pending_profiles().await.unwrap()[0].id;
    h.advance(20).await;
    let at = h.now();
    assert!(h.session.approve_profile(new).await.unwrap());
    let approved = h.session.approved_profiles().await.unwrap();
    assert_eq!(approved.iter().map(|p| p.id).collect::<Vec<_>>(), [new]);
    let rows = h.rows().await;
    let browser = rows.iter().find(|r| r.source == "browser").unwrap();
    assert_eq!(
        browser.ended_at,
        Some(at),
        "the old profile's row ends at the approve"
    );
    // The gate forgot the old token's event: a window focused now is not
    // allowed by it.
    h.focus(firefox("Docs", 2, at)).await;
    h.advance(1_000).await;
    let shell = h.shell_rows().await;
    assert_eq!(
        shell.last().map(|r| r.hidden_reason.as_deref()),
        Some(Some("no_work_signal"))
    );
    // The old token is refused; the new one is stored and authorises.
    let refused = h
        .session
        .on_extension(ext("firefox", TOKEN, BrowserKind::Focus, h.now()))
        .await
        .unwrap();
    assert_eq!(refused, None);
    assert_eq!(
        browser_rows(&h).await,
        1,
        "nothing stored for the old token"
    );
    let _ = old;
    h.focus(firefox("Docs", 3, h.now())).await;
    h.advance(100).await;
    let out = h
        .session
        .on_extension(ext("firefox", OTHER, BrowserKind::Focus, h.now()))
        .await
        .unwrap();
    assert!(
        matches!(out, Some(BrowserOutcome::Stored { for_gate: true, .. })),
        "{out:?}"
    );
    h.advance(2_000).await;
    let shell = h.shell_rows().await;
    assert_eq!(
        shell.last().map(|r| (r.hidden, r.hidden_reason.clone())),
        Some((false, None))
    );
    h.assert_privacy().await;
}
