//! Tauri command wrappers: each extracts the `AppCore` state and calls the
//! plain function of the same name.

use std::sync::Arc;

use tauri::State;

use crate::core::AppCore;
use crate::error::CommandError;
use crate::notices::{Condition, NoticeSnapshot};
use crate::ui::{
    EvidenceView, FailedBatchView, FeedPageView, HeaderInfo, PairingState, SessionView,
};

pub mod calendar;
pub mod day;
pub mod diagnostics;
pub mod feed;
pub mod notices;
pub mod privacy;
pub mod session;
pub mod settings;
pub mod setup;
pub mod studio;

type Core<'a> = State<'a, Arc<AppCore>>;

#[tauri::command]
async fn get_status(core: Core<'_>) -> Result<SessionView, CommandError> {
    session::get_status(&core).await
}

#[tauri::command]
async fn start_session(core: Core<'_>) -> Result<SessionView, CommandError> {
    session::start_session(&core).await
}

#[tauri::command]
async fn pause_session(core: Core<'_>, until_ms: Option<i64>) -> Result<SessionView, CommandError> {
    session::pause_session(&core, until_ms).await
}

#[tauri::command]
async fn resume_session(core: Core<'_>) -> Result<SessionView, CommandError> {
    session::resume_session(&core).await
}

#[tauri::command]
async fn stop_and_summarize(core: Core<'_>) -> Result<SessionView, CommandError> {
    session::stop_and_summarize(&core).await
}

#[tauri::command]
async fn cancel_summary(core: Core<'_>) -> Result<(), CommandError> {
    session::cancel_summary(&core).await
}

#[tauri::command]
async fn get_header(core: Core<'_>) -> Result<HeaderInfo, CommandError> {
    session::get_header(&core).await
}

#[tauri::command]
async fn get_pairing_state(core: Core<'_>) -> Result<PairingState, CommandError> {
    session::get_pairing_state(&core).await
}

#[tauri::command]
async fn get_notices(core: Core<'_>) -> Result<NoticeSnapshot, CommandError> {
    notices::get_notices(&core).await
}

#[tauri::command]
async fn dismiss_notice(core: Core<'_>, id: Condition) -> Result<(), CommandError> {
    notices::dismiss_notice(&core, id).await
}

#[tauri::command]
async fn notice_action(core: Core<'_>, id: Condition) -> Result<(), CommandError> {
    notices::notice_action(&core, id).await
}

#[tauri::command]
async fn discard_spilled(core: Core<'_>) -> Result<usize, CommandError> {
    notices::discard_spilled(&core).await
}

#[tauri::command]
async fn get_costs(
    core: Core<'_>,
    range: crate::costs::ChartRange,
) -> Result<crate::costs::CostsView, CommandError> {
    crate::costs::get_costs(&core, range).await
}

#[tauri::command]
async fn set_spend_cap(core: Core<'_>, usd: f64) -> Result<crate::costs::CostsView, CommandError> {
    crate::costs::set_spend_cap(&core, usd).await
}

#[tauri::command]
async fn get_calendar(
    core: Core<'_>,
    mode: calendar::GridMode,
    anchor: String,
) -> Result<calendar::CalendarView, CommandError> {
    calendar::get_calendar(&core, mode, anchor).await
}

#[tauri::command]
async fn get_feed(
    core: Core<'_>,
    before_ms: Option<i64>,
    before_id: Option<i64>,
) -> Result<FeedPageView, CommandError> {
    feed::get_feed(&core, before_ms, before_id).await
}

#[tauri::command]
async fn get_evidence(core: Core<'_>) -> Result<EvidenceView, CommandError> {
    feed::get_evidence(&core).await
}

#[tauri::command]
async fn get_failed_batches(core: Core<'_>) -> Result<Vec<FailedBatchView>, CommandError> {
    feed::get_failed_batches(&core).await
}

#[tauri::command]
async fn retry_batch(core: Core<'_>, batch_id: i64) -> Result<usize, CommandError> {
    feed::retry_batch(&core, batch_id).await
}

#[tauri::command]
async fn retry_batch_with_fallback(core: Core<'_>, batch_id: i64) -> Result<usize, CommandError> {
    feed::retry_batch_with_fallback(&core, batch_id).await
}

#[tauri::command]
async fn discard_batch(core: Core<'_>, batch_id: i64) -> Result<usize, CommandError> {
    feed::discard_batch(&core, batch_id).await
}

#[tauri::command]
async fn add_manual_task(core: Core<'_>, title: String, minutes: u32) -> Result<i64, CommandError> {
    day::add_manual_task(&core, title, minutes).await
}

#[tauri::command]
async fn get_day_overview(core: Core<'_>) -> Result<day::DayOverview, CommandError> {
    day::get_day_overview(&core).await
}

#[tauri::command]
async fn quit_app(app: tauri::AppHandle, core: Core<'_>) -> Result<(), CommandError> {
    session::quit_app(&core, &crate::window::TauriWindow(app)).await
}

#[tauri::command]
async fn open_link(app: tauri::AppHandle, id: notices::LinkId) -> Result<(), CommandError> {
    notices::open_link(&app, id).await
}

#[tauri::command]
async fn get_studio(core: Core<'_>) -> Result<studio::StudioView, CommandError> {
    studio::get_studio(&core).await
}

#[tauri::command]
async fn get_client_sections(
    core: Core<'_>,
    draft_id: i64,
    group: studio::GroupKind,
) -> Result<Vec<studio::SectionView>, CommandError> {
    studio::get_client_sections(&core, draft_id, group).await
}

#[tauri::command]
async fn get_personal(core: Core<'_>, draft_id: i64) -> Result<studio::PersonalView, CommandError> {
    studio::get_personal(&core, draft_id).await
}

#[tauri::command]
async fn save_draft(
    core: Core<'_>,
    draft_id: i64,
    done: Vec<studio::ItemView>,
    in_progress: Vec<studio::ItemView>,
    up_next: Vec<studio::ItemView>,
) -> Result<(), CommandError> {
    studio::save_draft(&core, draft_id, done, in_progress, up_next).await
}

#[tauri::command]
async fn regenerate(core: Core<'_>, sessions: Option<Vec<i64>>) -> Result<(), CommandError> {
    studio::regenerate(&core, sessions).await
}

#[tauri::command]
async fn cancel_regenerate(core: Core<'_>) -> Result<(), CommandError> {
    studio::cancel_regenerate(&core).await
}

#[tauri::command]
async fn set_yesterday_ref(core: Core<'_>, text: String) -> Result<(), CommandError> {
    studio::set_yesterday_ref(&core, text).await
}

#[tauri::command]
async fn reset_yesterday_ref(core: Core<'_>) -> Result<(), CommandError> {
    studio::reset_yesterday_ref(&core).await
}

#[tauri::command]
async fn copy_for_email(
    core: Core<'_>,
    draft_id: i64,
    view: studio::ViewKind,
    group: studio::GroupKind,
) -> Result<studio::CopyResult, CommandError> {
    studio::copy_for_email(&core, draft_id, view, group).await
}

#[tauri::command]
async fn export_markdown(
    core: Core<'_>,
    draft_id: i64,
    view: studio::ViewKind,
    group: studio::GroupKind,
    path: std::path::PathBuf,
) -> Result<(), CommandError> {
    studio::export_markdown(&core, draft_id, view, group, path).await
}

#[tauri::command]
async fn mark_as_sent(core: Core<'_>, draft_id: i64) -> Result<(), CommandError> {
    studio::mark_as_sent(&core, draft_id).await
}

#[tauri::command]
async fn unmark_today(core: Core<'_>) -> Result<(), CommandError> {
    studio::unmark_today(&core).await
}

#[tauri::command]
async fn summary_progress(core: Core<'_>) -> Result<Option<studio::ProgressView>, CommandError> {
    studio::summary_progress(&core).await
}

#[tauri::command]
async fn assign_title(core: Core<'_>, title: String, project_id: i64) -> Result<(), CommandError> {
    studio::assign_title(&core, title, project_id).await
}

#[tauri::command]
async fn get_privacy(core: Core<'_>) -> Result<privacy::PrivacyView, CommandError> {
    privacy::get_privacy(&core).await
}

#[tauri::command]
async fn get_helper_status(
    core: Core<'_>,
) -> Result<Option<crate::helper::HelperStatus>, CommandError> {
    privacy::get_helper_status(&core).await
}

#[tauri::command]
async fn get_setup(
    core: Core<'_>,
    include_helper: bool,
) -> Result<setup::SetupState, CommandError> {
    setup::get_setup(&core, include_helper).await
}

#[tauri::command]
async fn approve_profile(core: Core<'_>, id: i64) -> Result<PairingState, CommandError> {
    privacy::approve_profile(&core, id).await
}

#[tauri::command]
async fn ignore_profile(core: Core<'_>, id: i64) -> Result<PairingState, CommandError> {
    privacy::ignore_profile(&core, id).await
}

#[tauri::command]
async fn revoke_profile(core: Core<'_>, id: i64) -> Result<PairingState, CommandError> {
    privacy::revoke_profile(&core, id).await
}

#[tauri::command]
async fn install_browser_helper(
    core: Core<'_>,
) -> Result<crate::helper::HelperStatus, CommandError> {
    privacy::install_browser_helper(&core).await
}

#[tauri::command]
async fn pick_window_to_hide(core: Core<'_>) -> Result<Option<String>, CommandError> {
    privacy::pick_window_to_hide(&core).await
}

#[tauri::command]
async fn unhide_app(
    core: Core<'_>,
    wm_class: String,
) -> Result<Vec<privacy::HiddenAppView>, CommandError> {
    privacy::unhide_app(&core, wm_class).await
}

#[tauri::command]
async fn add_rule(
    core: Core<'_>,
    pattern: String,
    kind: privacy::RuleKindDto,
    mode: privacy::RuleModeDto,
    project: privacy::ProjectChoice,
) -> Result<privacy::RuleRowView, CommandError> {
    privacy::add_rule(&core, pattern, kind, mode, project).await
}

#[tauri::command]
async fn delete_rule(core: Core<'_>, id: i64) -> Result<(), CommandError> {
    privacy::delete_rule(&core, id).await
}

#[tauri::command]
async fn set_never_include(
    core: Core<'_>,
    lines: Vec<String>,
) -> Result<Vec<String>, CommandError> {
    privacy::set_never_include(&core, lines).await
}

#[tauri::command]
async fn get_openrouter(core: Core<'_>) -> Result<settings::OpenRouterView, CommandError> {
    settings::get_openrouter(&core).await
}

#[tauri::command]
async fn set_api_key(
    core: Core<'_>,
    key: String,
) -> Result<settings::OpenRouterView, CommandError> {
    settings::set_api_key(&core, key).await
}

#[tauri::command]
async fn test_key(core: Core<'_>) -> Result<settings::KeyTest, CommandError> {
    settings::test_key(&core).await
}

#[tauri::command]
async fn set_models(
    core: Core<'_>,
    model: String,
    fallback_models: Vec<String>,
) -> Result<settings::OpenRouterView, CommandError> {
    settings::set_models(&core, model, fallback_models).await
}

#[tauri::command]
async fn get_capture_settings(
    core: Core<'_>,
) -> Result<settings::CaptureSettingsView, CommandError> {
    settings::get_capture_settings(&core).await
}

#[tauri::command]
async fn set_capture_settings(
    core: Core<'_>,
    v: settings::CaptureSettingsView,
) -> Result<settings::CaptureSettingsView, CommandError> {
    settings::set_capture_settings(&core, v).await
}

#[tauri::command]
async fn get_diagnostics(core: Core<'_>) -> Result<diagnostics::DiagnosticsView, CommandError> {
    diagnostics::get_diagnostics(&core).await
}

#[tauri::command]
async fn export_diagnostics(core: Core<'_>, path: std::path::PathBuf) -> Result<(), CommandError> {
    diagnostics::export_diagnostics(&core, path, worklens_core::telemetry::default_log_dir()).await
}

/// Every command the webview may invoke (later tasks append).
pub fn handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        get_status,
        start_session,
        pause_session,
        resume_session,
        stop_and_summarize,
        cancel_summary,
        get_header,
        get_pairing_state,
        get_notices,
        dismiss_notice,
        notice_action,
        discard_spilled,
        get_feed,
        get_costs,
        get_calendar,
        set_spend_cap,
        get_evidence,
        get_failed_batches,
        retry_batch,
        retry_batch_with_fallback,
        discard_batch,
        add_manual_task,
        get_day_overview,
        get_studio,
        get_client_sections,
        get_personal,
        save_draft,
        regenerate,
        cancel_regenerate,
        set_yesterday_ref,
        reset_yesterday_ref,
        copy_for_email,
        export_markdown,
        mark_as_sent,
        unmark_today,
        summary_progress,
        assign_title,
        get_privacy,
        get_helper_status,
        get_setup,
        approve_profile,
        ignore_profile,
        revoke_profile,
        install_browser_helper,
        pick_window_to_hide,
        unhide_app,
        add_rule,
        delete_rule,
        set_never_include,
        get_openrouter,
        set_api_key,
        test_key,
        set_models,
        get_capture_settings,
        set_capture_settings,
        get_diagnostics,
        export_diagnostics,
        open_link,
        quit_app,
    ]
}
