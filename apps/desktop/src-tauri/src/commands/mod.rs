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

pub mod day;
pub mod feed;
pub mod notices;
pub mod session;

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
        get_evidence,
        get_failed_batches,
        retry_batch,
        retry_batch_with_fallback,
        discard_batch,
        add_manual_task,
        get_day_overview,
        open_link,
        quit_app,
    ]
}
