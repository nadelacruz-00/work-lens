//! WorkLens desktop shell (Tauri 2).

pub mod adapter;
pub mod llm;
pub mod settings;
#[cfg(test)]
mod testing;

/// Build and run the Tauri application.
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running WorkLens");
}
