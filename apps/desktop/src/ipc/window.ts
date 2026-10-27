import { getCurrentWindow, type Window } from "@tauri-apps/api/window";

/** An edge or corner of the window (`ResizeDirection` in @tauri-apps/api 2.12). */
export type ResizeDirection = Parameters<Window["startResizeDragging"]>[0];

/**
 * The close router's one webview entry: the close glyph and Ctrl+W both call
 * this, and Alt+F4 reaches the same place from the window manager. It asks
 * the window to close, never to hide; Rust's `CloseRequested` handler
 * (`window.rs` `on_close_requested`) prevents the close and routes it: hide
 * to the tray while a session runs, quit when idle, or the "Stop session and
 * quit?" modal (`close-requested`) when there is no tray.
 */
export async function closeWindow(): Promise<void> {
  await getCurrentWindow().close();
}

export async function minimizeWindow(): Promise<void> {
  await getCurrentWindow().minimize();
}

/** Starts a resize drag from `direction` (a 6 px window edge zone). */
export async function startResize(direction: ResizeDirection): Promise<void> {
  await getCurrentWindow().startResizeDragging(direction);
}
