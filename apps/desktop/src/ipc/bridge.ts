// The only module that talks to Tauri: every command and event goes through
// here, so tests mock this one module (src/test/bridge-mock.ts).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { save } from "@tauri-apps/plugin-dialog";

/** Invokes a Rust command; rejects with its `CommandError`. */
export function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(cmd, args);
}

/** Listens to a Rust event; resolves once listening, with the unsubscribe. */
export function subscribe<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
  return listen<T>(event, (e) => handler(e.payload));
}

/** The native save dialog for a Markdown file; resolves with the chosen path, or null when cancelled. */
export function pickMarkdownPath(defaultPath: string, filterName: string): Promise<string | null> {
  return save({ defaultPath, filters: [{ name: filterName, extensions: ["md"] }] });
}

/** The native save dialog for a zip file; resolves with the chosen path, or null when cancelled. */
export function pickZipPath(defaultPath: string, filterName: string): Promise<string | null> {
  return save({ defaultPath, filters: [{ name: filterName, extensions: ["zip"] }] });
}
