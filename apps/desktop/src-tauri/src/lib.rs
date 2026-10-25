//! WorkLens desktop shell (Tauri 2).

pub mod adapter;
pub mod commands;
pub mod core;
pub mod error;
pub mod llm;
pub mod notices;
pub mod pumps;
pub mod settings;
pub mod startup;
#[cfg(test)]
mod testing;
pub mod ui;
pub mod zone;

/// Builds and runs the Tauri application. Launch failures are shown by
/// `startup::setup` in a dialog before any webview exists.
pub fn run() {
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(commands::handler())
        .setup(startup::setup)
        .run(tauri::generate_context!());
    if let Err(e) = result {
        tracing::error!(error = %e, "WorkLens stopped with an error");
        std::process::exit(1);
    }
}
