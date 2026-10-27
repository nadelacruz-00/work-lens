//! The first-run checklist's state in one read: the key, the GNOME
//! extension, the browser helper's manifests and which browsers have a host
//! connected or a profile asking to pair. Logs carry counts only.

use serde::Serialize;
use worklens_core::rules::browser_title::{BrowserFamily, browser_family};

use crate::commands::settings::openrouter_view;
use crate::core::AppCore;
use crate::error::CommandError;
use crate::helper::{self, HelperStatus};
use crate::notices::{Condition, NoticePayload};

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SetupState {
    pub has_key: bool,
    pub key_verified: bool,
    /// "connected" | "missing" | "not_paired" | "too_old" | "unsupported"
    pub extension: &'static str,
    /// The extension interface the app needs, while `extension` is
    /// `too_old` and the extension reported it (the notice's `need`).
    pub extension_need: Option<u32>,
    /// `None` when the CLI was not asked, is missing, fails or times out.
    pub helper: Option<HelperStatus>,
    pub browsers: Vec<SetupBrowser>,
    pub approved_count: usize,
}

/// One detected browser family.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SetupBrowser {
    pub family: String,
    /// The helper's manifest for it is current.
    pub manifest_installed: bool,
    /// A native host of this family is connected.
    pub host_connected: bool,
    /// A profile of this family has asked to pair (pending or approved; an ignored one is not asking).
    pub requested: bool,
}

/// The extension notice as the checklist names it (no notice is
/// connected), with the needed interface while it is too old.
pub(crate) fn extension_state(core: &AppCore) -> (&'static str, Option<u32>) {
    match core.notices.payload(Condition::Extension) {
        Some(NoticePayload::Extension { state, need, .. }) => match state {
            "gone" => ("missing", None),
            "not_paired" => ("not_paired", None),
            "too_old" => ("too_old", need),
            _ => ("unsupported", None),
        },
        _ => ("connected", None),
    }
}

/// `include_helper == false` never runs the CLI (the 5 s extension poll):
/// `helper` is then `None` and `browsers` empty.
pub async fn get_setup(core: &AppCore, include_helper: bool) -> Result<SetupState, CommandError> {
    let key = openrouter_view(core);
    let helper = if include_helper {
        helper::helper_status(&core.cli_path()).await.ok()
    } else {
        None
    };
    let pending = core.session.pending_profiles().await?;
    let approved = core.session.approved_profiles().await?;
    let connected: Vec<BrowserFamily> = core
        .connected_browsers()
        .iter()
        .filter_map(|b| browser_family(b))
        .collect();
    let asked: Vec<BrowserFamily> = pending
        .iter()
        .chain(&approved)
        .filter_map(|p| browser_family(&p.browser))
        .collect();
    let browsers = helper
        .iter()
        .flat_map(|h| &h.browsers)
        .map(|b| {
            // A family the app can't name matches nothing.
            let family = browser_family(&b.family);
            SetupBrowser {
                family: b.family.clone(),
                manifest_installed: b.state == "installed",
                host_connected: family.is_some_and(|f| connected.contains(&f)),
                requested: family.is_some_and(|f| asked.contains(&f)),
            }
        })
        .collect();
    let (extension, extension_need) = extension_state(core);
    Ok(SetupState {
        has_key: key.has_key,
        key_verified: key.key_verified,
        extension,
        extension_need,
        helper,
        browsers,
        approved_count: approved.len(),
    })
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use worklens_core::events::browser::BrowserKind;
    #[cfg(unix)]
    use worklens_core::pairing::{ExtensionMessage, PairingToken};

    use super::*;
    #[cfg(unix)]
    use crate::testing::T0;
    use crate::testing::TestCore;

    // The helper stubs are shell scripts, so the CLI-backed tests are unix-only.
    #[cfg(unix)]
    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[cfg(unix)]
    #[tokio::test]
    async fn setup_maps_families_and_connection() {
        let t = TestCore::build();
        let dir = tempfile::tempdir().expect("dir");
        let cli = crate::helper::stub::write(
            dir.path(),
            r#"printf '%s\n' '{"appVersion":"0.1.0","hostVersion":"0.1.0","browsers":[{"family":"zen","state":"installed"},{"family":"chromium","state":"missing"}]}'"#,
        );
        t.core.set_cli_path(cli);
        t.core.helper_connected(1, "zen".into(), false);
        t.core
            .session
            .on_extension(ExtensionMessage {
                browser: Some("zen".into()),
                profile: "Work".into(),
                token: PairingToken::parse(TOKEN).expect("token"),
                kind: BrowserKind::Focus,
                url: Some("https://example.com/doc".into()),
                title: Some("Docs".into()),
                ts_ms: T0,
            })
            .await
            .expect("admitted");

        let setup = get_setup(&t.core, true).await.expect("setup");
        assert_eq!(
            setup.browsers,
            vec![
                SetupBrowser {
                    family: "zen".into(),
                    manifest_installed: true,
                    host_connected: true,
                    requested: true,
                },
                SetupBrowser {
                    family: "chromium".into(),
                    manifest_installed: false,
                    host_connected: false,
                    requested: false,
                },
            ]
        );
        assert_eq!(setup.approved_count, 0);
        assert_eq!(setup.extension, "connected");
        assert!(setup.helper.is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_ignored_profile_is_not_a_request() {
        let t = TestCore::build();
        let dir = tempfile::tempdir().expect("dir");
        let cli = crate::helper::stub::write(
            dir.path(),
            r#"printf '%s\n' '{"appVersion":"0.1.0","hostVersion":"0.1.0","browsers":[{"family":"zen","state":"installed"}]}'"#,
        );
        t.core.set_cli_path(cli);
        t.core
            .session
            .on_extension(ExtensionMessage {
                browser: Some("zen".into()),
                profile: "Work".into(),
                token: PairingToken::parse(TOKEN).expect("token"),
                kind: BrowserKind::Focus,
                url: Some("https://example.com/doc".into()),
                title: Some("Docs".into()),
                ts_ms: T0,
            })
            .await
            .expect("admitted");
        let id = t.core.session.pending_profiles().await.expect("p")[0].id;
        assert!(t.core.session.ignore_profile(id).await.expect("ignored"));
        let setup = get_setup(&t.core, true).await.expect("setup");
        assert!(!setup.browsers[0].requested);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn setup_without_helper_skips_the_cli() {
        let t = TestCore::build();
        let dir = tempfile::tempdir().expect("dir");
        t.core
            .set_cli_path(crate::helper::stub::healthy(dir.path()));
        let setup = get_setup(&t.core, false).await.expect("setup");
        assert_eq!(setup.helper, None);
        assert!(setup.browsers.is_empty());
        assert!(
            crate::helper::stub::calls(dir.path()).is_empty(),
            "the CLI never ran"
        );
    }

    #[tokio::test]
    async fn setup_maps_the_extension_notice() {
        let t = TestCore::build();
        t.core
            .notices
            .set(Condition::Extension, NoticePayload::extension("gone"));
        assert_eq!(
            get_setup(&t.core, false).await.expect("s").extension,
            "missing"
        );
        t.core
            .notices
            .set(Condition::Extension, NoticePayload::extension("not_paired"));
        assert_eq!(
            get_setup(&t.core, false).await.expect("s").extension,
            "not_paired"
        );
        assert_eq!(
            get_setup(&t.core, false).await.expect("s").extension_need,
            None
        );
    }

    #[tokio::test]
    async fn setup_carries_the_needed_interface_when_too_old() {
        let t = TestCore::build();
        t.core.notices.set(
            Condition::Extension,
            NoticePayload::Extension {
                state: "too_old",
                need: Some(3),
                found: Some(2),
            },
        );
        let s = get_setup(&t.core, false).await.expect("s");
        assert_eq!((s.extension, s.extension_need), ("too_old", Some(3)));
        let json = serde_json::to_value(&s).expect("json");
        assert_eq!(json["extensionNeed"], 3);
        // Unknown need: null, and the plain line.
        t.core
            .notices
            .set(Condition::Extension, NoticePayload::extension("too_old"));
        let s = get_setup(&t.core, false).await.expect("s");
        assert_eq!((s.extension, s.extension_need), ("too_old", None));
    }
}
