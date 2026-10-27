//! The system clipboard, written from Rust only (Copy for Email). The
//! webview never gets a clipboard permission, and the HTML never enters
//! the DOM.

/// Where Copy for Email writes; tests use a fake.
pub trait Clipboard: Send + Sync {
    /// Puts `html` on the clipboard with `text` as its plain-text
    /// alternative. The error text is for the log only.
    fn write_html(&self, html: &str, text: &str) -> Result<(), String>;
}

/// The clipboard-manager plugin (arboard). On a Wayland session without a
/// clipboard manager this fails, and Copy offers the text instead.
pub struct TauriClipboard(pub tauri::AppHandle);

impl Clipboard for TauriClipboard {
    fn write_html(&self, html: &str, text: &str) -> Result<(), String> {
        use tauri_plugin_clipboard_manager::ClipboardExt;
        self.0
            .clipboard()
            .write_html(html, Some(text))
            .map_err(|e| e.to_string())
    }
}
