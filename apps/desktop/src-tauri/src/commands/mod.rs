//! Tauri command wrappers: each extracts the `AppCore` state and calls the
//! plain function of the same name.

use std::sync::Arc;

use tauri::State;

use crate::core::AppCore;
use crate::error::CommandError;
use crate::ui::{HeaderInfo, PairingState, SessionView};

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
    ]
}
