//! Privacy & Browser Rules commands: the browser helper strip, the pairing
//! list, hidden apps (the window picker and Unhide), project rules and the
//! "never include" list. Logs carry ids and counts, never a title, URL,
//! pattern or token.

use serde::{Deserialize, Serialize};
use worklens_core::eod::model::Project;
use worklens_core::projects::{self, ProjectError};
use worklens_core::reports::feed::app_label;
use worklens_core::rules::project::{
    self, AddRuleError, RuleError, RuleKind, RuleMode, RuleRow, RuleTarget,
};
use worklens_platform::{CaptureError, ExtensionSettingsPatch};

use crate::core::AppCore;
use crate::error::CommandError;
use crate::helper::{self, HelperStatus};
use crate::notices::{Condition, NoticeCenter, NoticePayload};
use crate::ui::PairingState;

/// At most this many "never include" instructions...
pub const MAX_NEVER_INCLUDE: usize = 50;
/// ...of at most this many characters each.
pub const MAX_NEVER_INCLUDE_CHARS: usize = 200;

/// The whole Privacy view.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyView {
    /// `None` when the CLI is missing or did not answer.
    pub helper: Option<HelperStatus>,
    pub pairing: PairingState,
    /// The extension's hidden apps (`wm_class` values); `None` when the
    /// GNOME extension is unavailable.
    pub hidden_apps: Option<Vec<String>>,
    pub rules: Vec<RuleRowView>,
    /// The projects a rule can point at (archived ones left out).
    pub projects: Vec<ProjectRefView>,
    pub never_include: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RuleRowView {
    pub id: i64,
    pub pattern: String,
    /// "url" | "title" | "app"
    pub kind: &'static str,
    /// "substring" | "glob" | "regex"
    pub mode: &'static str,
    pub project_id: i64,
    pub project: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ProjectRefView {
    pub id: i64,
    pub name: String,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleKindDto {
    Url,
    Title,
    App,
}

impl From<RuleKindDto> for RuleKind {
    fn from(k: RuleKindDto) -> Self {
        match k {
            RuleKindDto::Url => RuleKind::Url,
            RuleKindDto::Title => RuleKind::Title,
            RuleKindDto::App => RuleKind::App,
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleModeDto {
    Substring,
    Glob,
    Regex,
}

impl From<RuleModeDto> for RuleMode {
    fn from(m: RuleModeDto) -> Self {
        match m {
            RuleModeDto::Substring => RuleMode::Substring,
            RuleModeDto::Glob => RuleMode::Glob,
            RuleModeDto::Regex => RuleMode::Regex,
        }
    }
}

/// `{ "existing": id }` or `{ "new": name }`.
#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProjectChoice {
    Existing(i64),
    New(String),
}

fn rule_view(r: &RuleRow, projects: &[Project]) -> RuleRowView {
    RuleRowView {
        id: r.id,
        pattern: r.pattern.clone(),
        kind: r.kind.as_str(),
        mode: r.mode.as_str(),
        project_id: r.project_id,
        project: projects
            .iter()
            .find(|p| p.id == r.project_id)
            .map(|p| p.name.clone())
            .unwrap_or_default(),
    }
}

fn platform_error(context: &'static str, e: &CaptureError) -> CommandError {
    tracing::warn!(context, error = %e, "extension call failed");
    CommandError::new("platform")
}

/// Reads the extension's hidden apps and hands them to the session (the
/// browser-family rule survives restarts); `None` when the extension is
/// unavailable. Also run after each `Link(Paired)`.
pub(crate) async fn sync_hidden_apps(core: &AppCore) -> Option<Vec<String>> {
    match core.platform.extension_settings().await {
        Ok(s) => {
            core.session.set_hidden_apps(s.hidden_apps.clone()).await;
            Some(s.hidden_apps)
        }
        Err(e) => {
            tracing::debug!(error = %e, "extension settings unavailable");
            None
        }
    }
}

pub async fn get_privacy(core: &AppCore) -> Result<PrivacyView, CommandError> {
    let cli = core.cli_path();
    let (helper, hidden_apps) = futures_util::future::join(
        async { helper::helper_status(&cli).await.ok() },
        sync_hidden_apps(core),
    )
    .await;
    let pairing = core.emit_pairing().await?;
    let (rules, projects) = core
        .session
        .with_store(|s| -> Result<_, worklens_core::store::StoreError> {
            let every = projects::all(s)?;
            let rules = project::list_rule_rows(s)?
                .iter()
                .map(|r| rule_view(r, &every))
                .collect::<Vec<_>>();
            let offered = projects::list(s)?
                .into_iter()
                .map(|p| ProjectRefView {
                    id: p.id,
                    name: p.name,
                })
                .collect::<Vec<_>>();
            Ok((rules, offered))
        })
        .await?;
    Ok(PrivacyView {
        helper,
        pairing,
        hidden_apps,
        rules,
        projects,
        never_include: core.settings.get().never_include,
    })
}

/// Approve a profile asking to pair (or an ignored one). An unsupported
/// browser is `unsupported_browser`. Approving one that supersedes an
/// approved profile revokes that one (the view warned first). The hosts
/// are asked to resync, so its current tab counts at once.
pub async fn approve_profile(core: &AppCore, id: i64) -> Result<PairingState, CommandError> {
    let changed = core.session.approve_profile(id).await?;
    tracing::info!(profile_id = id, changed, "browser profile approved");
    if changed {
        core.request_resync();
    }
    core.emit_pairing().await
}

pub async fn ignore_profile(core: &AppCore, id: i64) -> Result<PairingState, CommandError> {
    let changed = core.session.ignore_profile(id).await?;
    tracing::info!(profile_id = id, changed, "browser profile ignored");
    core.emit_pairing().await
}

pub async fn revoke_profile(core: &AppCore, id: i64) -> Result<PairingState, CommandError> {
    let changed = core.session.revoke_profile(id).await?;
    tracing::info!(profile_id = id, changed, "browser profile revoked");
    core.emit_pairing().await
}

pub async fn install_browser_helper(core: &AppCore) -> Result<HelperStatus, CommandError> {
    helper::install_helper(&core.cli_path()).await
}

/// Clears `Picking` when dropped, so it never outlives the pick.
struct Picking<'a>(&'a NoticeCenter);

impl Drop for Picking<'_> {
    fn drop(&mut self) {
        self.0.clear(Condition::Picking);
    }
}

/// The Shell's window picker: "Pick a window on screen…" while it runs;
/// the picked app is hidden after the fact for the local today (and the
/// current recording) and its label returned. No pick (Timeout, Escape)
/// is `None`. The extension adds the class to its own hidden-apps list.
pub async fn pick_window_to_hide(core: &AppCore) -> Result<Option<String>, CommandError> {
    let picked = {
        core.notices.set(Condition::Picking, NoticePayload::None);
        let _picking = Picking(&core.notices);
        core.platform.pick_window().await
    };
    let class = match picked {
        Ok(class) => class.trim().to_owned(),
        Err(CaptureError::Timeout) => return Ok(None),
        Err(e) => return Err(platform_error("pick window", &e)),
    };
    if class.is_empty() {
        return Ok(None);
    }
    let today = core.zone.today(core.clock.now_ms());
    let rows = core.session.hide_app(&class, &today).await?;
    tracing::info!(rows, "app hidden from the picker");
    Ok(Some(app_label(&class)))
}

/// Takes `wm_class` off the extension's hidden apps, then off the
/// session's; the extension's list as written.
pub async fn unhide_app(core: &AppCore, wm_class: String) -> Result<Vec<String>, CommandError> {
    let current = core
        .platform
        .extension_settings()
        .await
        .map_err(|e| platform_error("read hidden apps", &e))?;
    let list: Vec<String> = current
        .hidden_apps
        .into_iter()
        .filter(|a| *a != wm_class)
        .collect();
    core.platform
        .set_extension_settings(&ExtensionSettingsPatch {
            hidden_apps: Some(list.clone()),
            idle_threshold_minutes: None,
        })
        .await
        .map_err(|e| platform_error("write hidden apps", &e))?;
    core.session.unhide_app(&wm_class).await?;
    tracing::info!("app unhidden");
    Ok(list)
}

fn add_rule_error(e: AddRuleError) -> CommandError {
    match e {
        AddRuleError::Rule(e) => rule_error(e),
        AddRuleError::Project(ProjectError::Invalid(m)) => CommandError::validation(m),
        AddRuleError::Project(ProjectError::Store(s)) => s.into(),
        // `add_rule` resolves a duplicate name to that project.
        AddRuleError::Project(ProjectError::Duplicate(_)) => CommandError::new("validation"),
        AddRuleError::UnknownProject => CommandError::validation("Choose a project"),
    }
}

fn rule_error(e: RuleError) -> CommandError {
    match e {
        RuleError::Empty => CommandError::validation("Enter a pattern"),
        RuleError::TooLong => CommandError::validation("1,024 bytes at most"),
        RuleError::InvalidRegex(m) => {
            CommandError::validation_detail(format!("Invalid regex: {m}"))
        }
        RuleError::Unknown(_) => CommandError::new("validation"),
        RuleError::Store(s) => s.into(),
    }
}

/// Stores a project rule (trimmed pattern; substring or glob by default,
/// regex opt-in). Errors are `validation` with the inline copy.
pub async fn add_rule(
    core: &AppCore,
    pattern: String,
    kind: RuleKindDto,
    mode: RuleModeDto,
    project: ProjectChoice,
) -> Result<RuleRowView, CommandError> {
    let pattern = pattern.trim().to_owned();
    let target = match &project {
        ProjectChoice::Existing(id) => RuleTarget::Existing(*id),
        ProjectChoice::New(name) => RuleTarget::New(name),
    };
    let view = core
        .session
        .with_store(|s| -> Result<RuleRowView, CommandError> {
            let row = project::add_rule(s, &pattern, kind.into(), mode.into(), target)
                .map_err(add_rule_error)?;
            Ok(rule_view(&row, &projects::all(s)?))
        })
        .await?;
    tracing::info!(
        rule_id = view.id,
        kind = view.kind,
        mode = view.mode,
        "project rule added"
    );
    Ok(view)
}

pub async fn delete_rule(core: &AppCore, id: i64) -> Result<(), CommandError> {
    let deleted = core
        .session
        .with_store(|s| project::delete_rule(s, id))
        .await?;
    tracing::info!(rule_id = id, deleted, "project rule deleted");
    Ok(())
}

/// Stores the "never include" instructions pass 1 and pass 2 send: each
/// line trimmed, blank ones dropped, at most [`MAX_NEVER_INCLUDE`] of at
/// most [`MAX_NEVER_INCLUDE_CHARS`] characters. Returns what was stored.
pub async fn set_never_include(
    core: &AppCore,
    lines: Vec<String>,
) -> Result<Vec<String>, CommandError> {
    let lines: Vec<String> = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    if lines.len() > MAX_NEVER_INCLUDE {
        return Err(CommandError::validation("50 lines at most"));
    }
    if lines
        .iter()
        .any(|l| l.chars().count() > MAX_NEVER_INCLUDE_CHARS)
    {
        return Err(CommandError::validation("200 characters per line at most"));
    }
    let saved = core
        .save_settings(|s| s.never_include = lines.clone())
        .await?;
    tracing::info!(
        lines = saved.never_include.len(),
        "never-include list saved"
    );
    Ok(saved.never_include)
}

#[cfg(test)]
mod tests {
    use worklens_core::events::ShellFocus;
    use worklens_core::events::browser::BrowserKind;
    use worklens_core::pairing::{ExtensionMessage, PairingToken};
    use worklens_core::time::Clock;
    use worklens_platform::{ExtensionSettings, LinkStatus, PlatformEvent};

    use super::*;
    use crate::commands::session::start_session;
    use crate::notices::NoticeChange;
    use crate::testing::{MIN, Rig, T0, TestCore};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    fn message(browser: &str, token: &str, title: &str, ts: i64) -> ExtensionMessage {
        ExtensionMessage {
            browser: Some(browser.into()),
            profile: "Work".into(),
            token: PairingToken::parse(token).expect("token"),
            kind: BrowserKind::Focus,
            url: Some("https://example.com/doc".into()),
            title: Some(title.into()),
            ts_ms: ts,
        }
    }

    /// `browser`'s "Work" profile with `token` asks to pair; its id.
    async fn asks(t: &TestCore, browser: &str, token: &str) -> i64 {
        t.core
            .session
            .on_extension(message(browser, token, "Docs", t.clock.now_ms()))
            .await
            .expect("admitted");
        t.core
            .session
            .pending_profiles()
            .await
            .expect("pending")
            .into_iter()
            .find(|p| p.browser == browser)
            .expect("asking")
            .id
    }

    async fn focus(t: &TestCore, class: &str, title: &str) {
        t.core
            .session
            .on_focus(ShellFocus {
                wm_class: Some(class.into()),
                title: Some(title.into()),
                window_id: Some(7),
                hidden: false,
                hidden_reason: None,
                ts_ms: t.clock.now_ms(),
            })
            .await
            .expect("focus");
    }

    /// `(hidden, title)` of the newest shell row.
    async fn last_shell(t: &TestCore) -> (bool, Option<String>) {
        t.core
            .session
            .with_store(|s| {
                s.test_conn()
                    .query_row(
                        "SELECT hidden, title FROM events WHERE source = 'shell'
                         ORDER BY id DESC LIMIT 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .expect("row")
            })
            .await
    }

    fn picking(t: &TestCore) -> Vec<bool> {
        t.sink
            .notices()
            .into_iter()
            .filter(|n: &NoticeChange| n.id == Condition::Picking)
            .map(|n| n.active)
            .collect()
    }

    #[tokio::test]
    async fn missing_cli_gives_null_helper() {
        let t = TestCore::build();
        let view = get_privacy(&t.core).await.expect("view");
        assert_eq!(view.helper, None, "TestCore's CLI does not exist");
        assert_eq!(view.hidden_apps, Some(Vec::new()));
        assert!(view.rules.is_empty() && view.projects.is_empty());

        t.platform
            .set_settings_error(Some(CaptureError::Backend("unsupported".into())));
        let view = get_privacy(&t.core).await.expect("view");
        assert_eq!(view.hidden_apps, None, "extension unavailable");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn get_privacy_reads_the_helper_rules_and_never_include() {
        let t = TestCore::build();
        let dir = tempfile::tempdir().expect("dir");
        t.core
            .set_cli_path(crate::helper::stub::healthy(dir.path()));
        add_rule(
            &t.core,
            " tracker.example.com ".into(),
            RuleKindDto::Url,
            RuleModeDto::Substring,
            ProjectChoice::New("Client A".into()),
        )
        .await
        .expect("rule");
        set_never_include(&t.core, vec!["Example Corp salaries".into()])
            .await
            .expect("saved");
        t.platform.set_extension_settings_now(ExtensionSettings {
            hidden_apps: vec!["org.gnome.Nautilus".into()],
            idle_threshold_minutes: 5,
        });
        let view = get_privacy(&t.core).await.expect("view");
        assert_eq!(
            view.helper.map(|h| h.browsers.len()),
            Some(2),
            "the stub's status"
        );
        assert_eq!(
            view.hidden_apps,
            Some(vec!["org.gnome.Nautilus".to_string()])
        );
        assert_eq!(view.rules.len(), 1);
        assert_eq!(
            (
                view.rules[0].pattern.as_str(),
                view.rules[0].kind,
                view.rules[0].mode,
                view.rules[0].project.as_str()
            ),
            ("tracker.example.com", "url", "substring", "Client A")
        );
        assert_eq!(view.projects.len(), 1);
        assert_eq!(view.never_include, ["Example Corp salaries"]);
    }

    #[tokio::test]
    async fn approve_unsupported_maps_to_unsupported_browser() {
        let t = TestCore::build();
        let id = asks(&t, "midori", TOKEN).await;
        let state = crate::commands::session::get_pairing_state(&t.core)
            .await
            .expect("state");
        assert!(!state.pending[0].supported);
        let err = approve_profile(&t.core, id).await.expect_err("refused");
        assert_eq!(err.code, "unsupported_browser");
        assert_eq!(
            err.message,
            "This browser isn't supported yet, so this profile can't be approved."
        );
        assert_eq!(
            t.core
                .session
                .pending_profiles()
                .await
                .expect("pending")
                .len(),
            1,
            "still asking"
        );
    }

    #[tokio::test]
    async fn approve_supersedes_and_re_emits_pairing() {
        let t = TestCore::build();
        let old = asks(&t, "firefox", TOKEN).await;
        approve_profile(&t.core, old).await.expect("approved");
        // The extension's Reset pairing: same browser and name, new token.
        let new = asks(&t, "firefox", OTHER).await;
        let before = t.sink.pairings().len();
        let shown = crate::commands::session::get_pairing_state(&t.core)
            .await
            .expect("state");
        assert_eq!(shown.pending[0].supersedes, Some(old), "the view warns");

        let state = approve_profile(&t.core, new).await.expect("approved");
        assert_eq!(
            state.approved.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![new],
            "the old profile is replaced"
        );
        assert!(state.pending.is_empty());
        let emitted = t.sink.pairings();
        assert!(emitted.len() > before + 1, "re-emitted");
        assert_eq!(emitted.last(), Some(&state));
        assert!(t.host.resyncs() >= 1, "the hosts resync after an approve");

        // Ignore and Revoke re-emit too.
        const THIRD: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let third = asks(&t, "chrome", THIRD).await;
        let n = t.sink.pairings().len();
        let state = ignore_profile(&t.core, third).await.expect("ignored");
        assert_eq!(state.ignored.len(), 1);
        let state = revoke_profile(&t.core, new).await.expect("revoked");
        assert!(state.approved.is_empty());
        assert_eq!(t.sink.pairings().len(), n + 2);
    }

    #[tokio::test]
    async fn pick_sets_and_clears_picking_and_hides_for_today() {
        // UTC+8: at T0 (08:00 UTC) the local day began at 16:00 UTC the
        // day before, so a row at 18:00 UTC yesterday is today's.
        let mut rig = Rig::new();
        rig.parts.zone =
            crate::zone::Zone::Fixed(chrono::FixedOffset::east_opt(8 * 3600).expect("offset"));
        let t = rig.build();
        let local_today_utc_yesterday = T0 - 14 * 60 * MIN;
        let before_local_day = T0 - 17 * 60 * MIN;
        t.core
            .session
            .with_store(|s| {
                for at in [local_today_utc_yesterday, before_local_day] {
                    s.test_conn()
                        .execute(
                            "INSERT INTO events(source, app_id, title, started_at, ended_at)
                             VALUES ('shell', 'code', 'plan.rs', ?1, ?2)",
                            [at, at + 10 * MIN],
                        )
                        .expect("row");
                }
            })
            .await;
        start_session(&t.core).await.expect("start");
        focus(&t, "code", "secret.rs").await;
        t.platform.push_pick(Ok("code".into()));

        let label = pick_window_to_hide(&t.core).await.expect("picked");
        assert_eq!(label.as_deref(), Some("Code"));
        assert_eq!(
            picking(&t),
            [true, false],
            "set while picking, then cleared"
        );
        assert!(!t.core.notices.is_active(Condition::Picking));
        let visible = |at: i64| {
            let core = t.core.clone();
            async move {
                core.session
                    .with_store(move |s| {
                        s.test_conn()
                            .query_row(
                                "SELECT hidden = 0 FROM events WHERE started_at = ?1 AND source = 'shell'",
                                [at],
                                |r| r.get::<_, bool>(0),
                            )
                            .expect("row")
                    })
                    .await
            }
        };
        assert!(
            !visible(local_today_utc_yesterday).await,
            "the local today's row"
        );
        assert!(
            visible(before_local_day).await,
            "yesterday's row is not touched"
        );
        assert!(!visible(T0).await, "the current recording's row");
        assert_eq!(
            t.platform.extension_settings_now().hidden_apps,
            ["code"],
            "the extension keeps the list"
        );
    }

    #[tokio::test]
    async fn pick_timeout_hides_nothing() {
        let t = TestCore::build();
        start_session(&t.core).await.expect("start");
        focus(&t, "code", "main.rs").await;
        t.platform.push_pick(Err(CaptureError::Timeout));
        assert_eq!(pick_window_to_hide(&t.core).await.expect("no pick"), None);
        assert_eq!(picking(&t), [true, false]);
        let hidden: i64 = t
            .core
            .session
            .with_store(|s| {
                s.test_conn()
                    .query_row("SELECT count(*) FROM events WHERE hidden = 1", [], |r| {
                        r.get(0)
                    })
                    .expect("count")
            })
            .await;
        assert_eq!(hidden, 0);

        t.platform
            .push_pick(Err(CaptureError::Backend("gone".into())));
        let err = pick_window_to_hide(&t.core).await.expect_err("failed");
        assert_eq!(err.code, "platform");
        assert_eq!(
            picking(&t),
            [true, false, true, false],
            "cleared on error too"
        );
    }

    #[tokio::test]
    async fn unhide_writes_the_extension_list_and_core() {
        let t = TestCore::build();
        start_session(&t.core).await.expect("start");
        t.platform.set_extension_settings_now(ExtensionSettings {
            hidden_apps: vec!["org.gnome.Nautilus".into()],
            idle_threshold_minutes: 5,
        });
        t.platform.push_pick(Ok("code".into()));
        pick_window_to_hide(&t.core).await.expect("picked");
        focus(&t, "code", "a.rs").await;
        assert_eq!(
            last_shell(&t).await,
            (true, None),
            "hidden while on the list"
        );

        let list = unhide_app(&t.core, "code".into()).await.expect("unhidden");
        assert_eq!(list, ["org.gnome.Nautilus"]);
        let patches = t.platform.settings_patches();
        assert_eq!(
            patches
                .last()
                .map(|p| (p.hidden_apps.clone(), p.idle_threshold_minutes)),
            Some((Some(vec!["org.gnome.Nautilus".to_string()]), None))
        );
        assert_eq!(
            t.platform.extension_settings_now().hidden_apps,
            ["org.gnome.Nautilus"]
        );
        t.clock.set_ms(T0 + MIN);
        focus(&t, "code", "b.rs").await;
        assert_eq!(
            last_shell(&t).await,
            (false, Some("b.rs".into())),
            "core records it again"
        );

        t.platform
            .set_settings_error(Some(CaptureError::Backend("unsupported".into())));
        assert_eq!(
            unhide_app(&t.core, "org.gnome.Nautilus".into())
                .await
                .expect_err("no extension")
                .code,
            "platform"
        );
    }

    #[tokio::test]
    async fn a_paired_link_restores_the_hidden_browser_rule() {
        let t = TestCore::build();
        let id = asks(&t, "firefox", TOKEN).await;
        approve_profile(&t.core, id).await.expect("approved");
        start_session(&t.core).await.expect("start");
        t.core
            .session
            .set_helper_connected(true)
            .await
            .expect("helper");
        t.platform.set_extension_settings_now(ExtensionSettings {
            hidden_apps: vec!["firefox".into()],
            idle_threshold_minutes: 5,
        });
        crate::pumps::tests::feed(&t, vec![PlatformEvent::Link(LinkStatus::Paired)]).await;
        let out = t
            .core
            .session
            .on_extension(message("firefox", TOKEN, "Secret plan", t.clock.now_ms()))
            .await
            .expect("admitted");
        assert_eq!(out, None, "a hidden browser's events are dropped");
    }

    #[tokio::test]
    async fn invalid_regex_returns_its_message() {
        let t = TestCore::build();
        let err = add_rule(
            &t.core,
            "(unclosed".into(),
            RuleKindDto::Title,
            RuleModeDto::Regex,
            ProjectChoice::New("Client A".into()),
        )
        .await
        .expect_err("invalid");
        assert_eq!(err.code, "validation");
        assert!(
            err.message.starts_with("Invalid regex: "),
            "{}",
            err.message
        );
        assert!(err.message.contains("unclosed group"), "{}", err.message);
        let projects = t
            .core
            .session
            .with_store(projects::all)
            .await
            .expect("projects");
        assert!(
            projects.is_empty(),
            "no project is created for a refused rule"
        );

        let check = |pattern: String, project: ProjectChoice, message: &'static str| {
            let core = t.core.clone();
            async move {
                let err = add_rule(&core, pattern, RuleKindDto::Url, RuleModeDto::Glob, project)
                    .await
                    .expect_err("refused");
                assert_eq!((err.code, err.message.as_str()), ("validation", message));
            }
        };
        check(
            "   ".into(),
            ProjectChoice::New("A".into()),
            "Enter a pattern",
        )
        .await;
        check(
            "a".repeat(1025),
            ProjectChoice::New("A".into()),
            "1,024 bytes at most",
        )
        .await;
        check(
            "a*".into(),
            ProjectChoice::New(" ".into()),
            "Name the project",
        )
        .await;
        check(
            "a*".into(),
            ProjectChoice::New("x".repeat(81)),
            "80 characters at most",
        )
        .await;
        check("a*".into(), ProjectChoice::Existing(42), "Choose a project").await;

        // A new name that exists is that project.
        let first = add_rule(
            &t.core,
            "a*".into(),
            RuleKindDto::App,
            RuleModeDto::Glob,
            ProjectChoice::New("Project B".into()),
        )
        .await
        .expect("rule");
        let second = add_rule(
            &t.core,
            "b*".into(),
            RuleKindDto::App,
            RuleModeDto::Glob,
            ProjectChoice::New("project b".into()),
        )
        .await
        .expect("rule");
        assert_eq!(first.project_id, second.project_id);
        delete_rule(&t.core, first.id).await.expect("deleted");
        let view = get_privacy(&t.core).await.expect("view");
        assert_eq!(
            view.rules.iter().map(|r| r.id).collect::<Vec<_>>(),
            [second.id]
        );
    }

    #[tokio::test]
    async fn never_include_is_trimmed_and_bounded() {
        let t = TestCore::build();
        let saved = set_never_include(
            &t.core,
            vec![
                "  Example Corp salaries  ".into(),
                String::new(),
                "   ".into(),
                "Client A's codename".into(),
            ],
        )
        .await
        .expect("saved");
        let want = ["Example Corp salaries", "Client A's codename"];
        assert_eq!(saved, want);
        assert_eq!(
            t.core.settings.get().never_include,
            want,
            "pass 2 reads this"
        );
        let stored = t
            .core
            .session
            .with_store(worklens_core::settings::load)
            .await
            .expect("load");
        assert_eq!(stored.never_include, want, "persisted");

        let mut many = vec!["x".to_string(); 50];
        many.push("   ".into());
        assert_eq!(
            set_never_include(&t.core, many.clone())
                .await
                .expect("50 + a blank")
                .len(),
            50
        );
        many.push("y".into());
        let err = set_never_include(&t.core, many).await.expect_err("51");
        assert_eq!(
            (err.code, err.message.as_str()),
            ("validation", "50 lines at most")
        );
        let err = set_never_include(&t.core, vec!["é".repeat(201)])
            .await
            .expect_err("long");
        assert_eq!(
            (err.code, err.message.as_str()),
            ("validation", "200 characters per line at most")
        );
        assert!(
            set_never_include(&t.core, vec!["é".repeat(200)])
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn the_privacy_view_carries_no_token_or_event_url() {
        let t = TestCore::build();
        let id = asks(&t, "firefox", TOKEN).await;
        approve_profile(&t.core, id).await.expect("approved");
        start_session(&t.core).await.expect("start");
        t.core
            .session
            .on_extension(message("firefox", TOKEN, "Docs", t.clock.now_ms()))
            .await
            .expect("stored");
        add_rule(
            &t.core,
            "tracker".into(),
            RuleKindDto::Url,
            RuleModeDto::Substring,
            ProjectChoice::New("Client A".into()),
        )
        .await
        .expect("rule");
        let json = serde_json::to_value(get_privacy(&t.core).await.expect("view")).expect("json");
        let text = json.to_string();
        assert!(!text.contains(TOKEN), "{text}");
        assert!(!text.contains("example.com"), "no event URL: {text}");
        assert!(!text.contains("Docs"), "no event title: {text}");
        fn keys(v: &serde_json::Value, out: &mut Vec<String>) {
            match v {
                serde_json::Value::Object(m) => {
                    for (k, v) in m {
                        out.push(k.to_ascii_lowercase());
                        keys(v, out);
                    }
                }
                serde_json::Value::Array(a) => a.iter().for_each(|v| keys(v, out)),
                _ => {}
            }
        }
        let mut all = Vec::new();
        keys(&json, &mut all);
        assert!(
            all.iter()
                .all(|k| !k.contains("token") && !k.contains("url") && !k.contains("sha")),
            "{all:?}"
        );
    }

    #[test]
    fn dtos_deserialise_from_the_webview() {
        let p: ProjectChoice = serde_json::from_str(r#"{"existing":3}"#).expect("existing");
        assert_eq!(p, ProjectChoice::Existing(3));
        let p: ProjectChoice = serde_json::from_str(r#"{"new":"Client A"}"#).expect("new");
        assert_eq!(p, ProjectChoice::New("Client A".into()));
        let k: RuleKindDto = serde_json::from_str(r#""url""#).expect("kind");
        assert_eq!(RuleKind::from(k), RuleKind::Url);
        let m: RuleModeDto = serde_json::from_str(r#""regex""#).expect("mode");
        assert_eq!(RuleMode::from(m), RuleMode::Regex);
    }
}
