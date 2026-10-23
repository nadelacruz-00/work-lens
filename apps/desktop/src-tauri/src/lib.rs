//! WorkLens desktop shell (Tauri 2).

/// Build and run the Tauri application.
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running WorkLens");
}
