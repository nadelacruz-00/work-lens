import { getCurrentWindow } from "@tauri-apps/api/window";

/**
 * The close glyph and Ctrl+W both land here. This asks the window to close
 * (never hide); Rust's close handler decides between hide-to-tray and quit.
 * Task 9 replaces this body with the close router.
 */
export async function closeWindow(): Promise<void> {
  await getCurrentWindow().close();
}
