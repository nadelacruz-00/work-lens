import { getCurrentWindow } from "@tauri-apps/api/window";

/**
 * The close router's one webview entry: Cmd+W calls this, and the red
 * traffic light reaches the same place from the window server. It asks
 * the window to close, never to hide; Rust's `CloseRequested` handler
 * (`window.rs` `on_close_requested`) prevents the close and routes it: hide
 * to the tray while a session runs, quit when idle, or the "Stop session and
 * quit?" modal (`close-requested`) when there is no tray.
 */
export async function closeWindow(): Promise<void> {
  await getCurrentWindow().close();
}
