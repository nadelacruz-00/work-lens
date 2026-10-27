//! WorkLens desktop shell (Tauri 2).

pub mod adapter;
pub mod clipboard;
pub mod commands;
pub mod core;
pub mod costs;
pub mod error;
pub mod helper;
pub mod llm;
pub mod notices;
pub mod pumps;
pub mod settings;
pub mod startup;
#[cfg(test)]
mod testing;
pub mod tray;
pub mod ui;
pub mod window;
pub mod zone;

/// Builds and runs the Tauri application. Launch failures are shown by
/// `startup::setup` in a dialog before any webview exists. Every close of
/// the main window goes through `window::on_close_requested`; every exit
/// (`ExitRequested`, `Exit`) through `window::on_run_event`, so the session
/// is shut down before the process ends.
pub fn run() {
    // Logs go to the data dir's log folder for the life of the process; a
    // folder that cannot be written leaves the app running without a file.
    let _logs = worklens_core::telemetry::default_log_dir().and_then(|dir| {
        worklens_core::telemetry::init_logging(&dir, worklens_core::telemetry::KEEP_DAYS)
            .map_err(|e| eprintln!("worklens: logging disabled: {e}"))
            .ok()
    });
    let built = tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(commands::handler())
        .on_window_event(window::on_window_event)
        .setup(startup::setup)
        .build(tauri::generate_context!());
    match built {
        Ok(app) => app.run(window::on_run_event),
        Err(e) => {
            tracing::error!(error = %e, "WorkLens stopped with an error");
            std::process::exit(1);
        }
    }
}
