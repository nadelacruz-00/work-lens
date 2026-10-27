//! Hiding a browser app (the Privacy picker, S6b Task 6): its family's
//! browser rows lose their titles and URLs, and while it is hidden that
//! family's extension events are dropped, so a hidden browser's tab titles
//! never reach pass 2.

use super::*;
use crate::pairing::{ExtensionMessage, PairingToken};

const FIREFOX_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const CHROME_TOKEN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

fn msg(browser: &str, token: &str, title: &str, ts: Millis) -> ExtensionMessage {
    ExtensionMessage {
        browser: Some(browser.into()),
        profile: "Work".into(),
        token: PairingToken::parse(token).unwrap(),
        kind: BrowserKind::Focus,
        url: Some(format!("https://example.test/{browser}")),
        title: Some(title.into()),
        ts_ms: ts,
    }
}

/// Pair `token` from `browser` while idle (it asks, then is approved).
async fn pair(h: &Harness, browser: &str, token: &str) {
    let mut ask = msg(browser, token, "", h.now());
    ask.kind = BrowserKind::Blur;
    ask.title = None;
    h.session.on_extension(ask).await.unwrap();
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
}

/// Firefox and Chrome work profiles paired, recording, helper connected.
async fn recording_two_browsers() -> Harness {
    let h = harness();
    pair(&h, "firefox", FIREFOX_TOKEN).await;
    pair(&h, "chrome", CHROME_TOKEN).await;
    h.session.start().await.unwrap();
    h.session.set_helper_connected(true).await.unwrap();
    h
}

async fn send(h: &Harness, browser: &str, token: &str, title: &str) -> Option<BrowserOutcome> {
    let out = h
        .session
        .on_extension(msg(browser, token, title, h.now()))
        .await
        .unwrap();
    run_ready().await;
    out
}

/// `(title, url, hidden, hidden_reason, ended_at)` of each browser row of
/// `browser`, by id.
async fn browser_rows(
    h: &Harness,
    browser: &str,
) -> Vec<(
    Option<String>,
    Option<String>,
    bool,
    Option<String>,
    Option<Millis>,
)> {
    let browser = browser.to_owned();
    h.session
        .with_store(move |s| {
            let mut stmt = s
                .conn()
                .prepare(
                    "SELECT title, url, hidden, hidden_reason, ended_at FROM events
                     WHERE source = 'browser' AND browser = ?1 ORDER BY id",
                )
                .unwrap();
            stmt.query_map([browser], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
        })
        .await
}

/// The day's pass-2 input as the model would get it.
async fn pass2_json(h: &Harness) -> String {
    let input = h
        .session
        .with_store(|s| crate::eod::pass2::build_input(s, &day(), Vec::new(), None))
        .await
        .unwrap();
    serde_json::to_string(&input).unwrap()
}

#[tokio::test]
async fn hiding_a_browser_hides_its_family_rows_and_drops_its_events() {
    let h = recording_two_browsers().await;
    assert!(matches!(
        send(&h, "firefox", FIREFOX_TOKEN, "Secret plan").await,
        Some(BrowserOutcome::Stored { .. })
    ));
    h.advance(MIN).await;
    assert!(matches!(
        send(&h, "chrome", CHROME_TOKEN, "Client A board").await,
        Some(BrowserOutcome::Stored { .. })
    ));
    h.advance(MIN).await;
    assert!(
        pass2_json(&h).await.contains("Secret plan"),
        "before the hide"
    );

    let hidden = h.session.hide_app("firefox", &day()).await.unwrap();
    assert_eq!(hidden, 1, "the firefox browser row");
    let hide_at = h.now();
    assert_eq!(
        browser_rows(&h, "firefox").await,
        vec![(None, None, true, Some("hidden_app".into()), Some(hide_at))],
        "title and URL gone; the open row ends at the hide"
    );
    let chrome = browser_rows(&h, "chrome").await;
    assert_eq!(
        (chrome[0].0.as_deref(), chrome[0].2),
        (Some("Client A board"), false),
        "another family is untouched"
    );

    // While hidden, the family's events are dropped: nothing stored.
    h.advance(MIN).await;
    assert_eq!(
        send(&h, "firefox", FIREFOX_TOKEN, "Secret plan v2").await,
        None
    );
    assert_eq!(browser_rows(&h, "firefox").await.len(), 1);
    assert!(matches!(
        send(&h, "chrome", CHROME_TOKEN, "Client A board 2").await,
        Some(BrowserOutcome::Stored { .. })
    ));

    // End to end: no hidden tab title reaches pass 2.
    let json = pass2_json(&h).await;
    assert!(!json.contains("Secret plan"), "{json}");
    assert!(json.contains("Client A board"), "{json}");
    h.assert_privacy().await;
}

#[tokio::test]
async fn unhide_re_allows_the_family() {
    let h = recording_two_browsers().await;
    h.session.hide_app("firefox", &day()).await.unwrap();
    assert_eq!(send(&h, "firefox", FIREFOX_TOKEN, "Docs").await, None);
    h.session.unhide_app("firefox").await.unwrap();
    h.advance(MIN).await;
    assert!(matches!(
        send(&h, "firefox", FIREFOX_TOKEN, "Docs").await,
        Some(BrowserOutcome::Stored { .. })
    ));
    let rows = browser_rows(&h, "firefox").await;
    assert_eq!((rows.len(), rows[0].0.as_deref()), (1, Some("Docs")));
}

#[tokio::test]
async fn set_hidden_apps_restores_the_family_rule_without_touching_rows() {
    let h = recording_two_browsers().await;
    assert!(matches!(
        send(&h, "firefox", FIREFOX_TOKEN, "Docs").await,
        Some(BrowserOutcome::Stored { .. })
    ));
    h.advance(MIN).await;

    // A restart's list from the extension: the rule, no rewrite.
    h.session
        .set_hidden_apps(vec![" firefox ".into(), "org.gnome.Nautilus".into()])
        .await;
    let rows = browser_rows(&h, "firefox").await;
    assert_eq!(
        (rows.len(), rows[0].0.as_deref(), rows[0].2),
        (1, Some("Docs"), false),
        "rows already written stay as they are"
    );
    assert_eq!(send(&h, "firefox", FIREFOX_TOKEN, "Bank").await, None);
    assert_eq!(browser_rows(&h, "firefox").await.len(), 1, "nothing stored");
    assert!(matches!(
        send(&h, "chrome", CHROME_TOKEN, "Client A board").await,
        Some(BrowserOutcome::Stored { .. })
    ));

    // The list replaces the set: without firefox it is allowed again.
    h.session
        .set_hidden_apps(vec!["org.gnome.Nautilus".into()])
        .await;
    h.advance(MIN).await;
    assert!(matches!(
        send(&h, "firefox", FIREFOX_TOKEN, "Docs 2").await,
        Some(BrowserOutcome::Stored { .. })
    ));
}

#[tokio::test]
async fn hiding_a_browser_forgets_its_familys_gate_events() {
    let h = recording_two_browsers().await;
    // A Firefox work tab reported just before the hide...
    assert!(matches!(
        send(&h, "firefox", FIREFOX_TOKEN, "Docs").await,
        Some(BrowserOutcome::Stored { .. })
    ));
    h.session.hide_app("firefox", &day()).await.unwrap();
    // ...must not authorise another Firefox-family window class.
    h.focus(win("firefox-esr", "Docs — Mozilla Firefox", 4, h.now()))
        .await;
    h.advance(1_000).await;
    let row = h.shell_rows().await.pop().expect("the firefox-esr row");
    assert!(row.hidden, "{row:?}");
    assert_eq!(row.hidden_reason.as_deref(), Some("no_work_signal"));
    assert_eq!(h.capturer.calls(), 0);
    h.assert_privacy().await;
}

#[tokio::test]
async fn a_hidden_browser_counts_its_hidden_minutes_once() {
    let h = recording_two_browsers().await;
    assert!(matches!(
        send(&h, "firefox", FIREFOX_TOKEN, "Docs").await,
        Some(BrowserOutcome::Stored { .. })
    ));
    h.focus(firefox("Docs", 1, h.now())).await;
    h.advance(60 * MIN).await;
    h.session.hide_app("firefox", &day()).await.unwrap();
    // Another window ends the (now hidden) firefox shell row.
    h.focus(win("code", "a.rs", 2, h.now())).await;
    h.advance(MIN).await;
    let rows = h.shell_rows().await;
    assert!(rows[0].hidden, "{rows:?}");
    assert!(browser_rows(&h, "firefox").await[0].2, "browser row hidden");

    let input = h
        .session
        .with_store(|s| crate::eod::pass2::build_input(s, &day(), Vec::new(), None))
        .await
        .unwrap();
    // The hidden shell row and the hidden browser row over it: one hour.
    assert_eq!(input.hidden_minutes, 60, "{input:?}");
    h.assert_privacy().await;
}

#[tokio::test]
async fn set_hidden_apps_forgets_a_newly_hidden_familys_gate_events() {
    let h = recording_two_browsers().await;
    // A Firefox work tab reported just before the list arrives...
    assert!(matches!(
        send(&h, "firefox", FIREFOX_TOKEN, "Docs").await,
        Some(BrowserOutcome::Stored { .. })
    ));
    h.session.set_hidden_apps(vec!["firefox".into()]).await;
    // ...must not authorise another Firefox-family window class.
    h.focus(win("firefox-esr", "Docs — Mozilla Firefox", 4, h.now()))
        .await;
    h.advance(1_000).await;
    let row = h.shell_rows().await.pop().expect("the firefox-esr row");
    assert!(row.hidden, "{row:?}");
    assert_eq!(row.hidden_reason.as_deref(), Some("no_work_signal"));
    assert_eq!(h.capturer.calls(), 0);
    h.assert_privacy().await;
}
