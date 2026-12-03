import { useEffect } from "react";
import type { ViewId } from "./nav";

export type ShortcutAction =
  | "startStop"
  | "copyForEmail"
  | "settings"
  | "close"
  | "dismiss"
  | `view:${ViewId}`;

/** The one keydown table, as documentation and as the spec the tests follow. */
export const SHORTCUTS: { keys: string; action: string }[] = [
  { keys: "Cmd+Shift+S", action: "startStop" },
  { keys: "Cmd+Shift+C", action: "copyForEmail" },
  { keys: "Cmd+,", action: "settings" },
  { keys: "Cmd+1..4", action: "view" },
  { keys: "Cmd+W", action: "close" },
  { keys: "Escape", action: "dismiss" },
];

const VIEW_KEYS: Record<string, ViewId> = { "1": "live", "2": "privacy", "3": "costs", "4": "calendar" };

/** Which action a keydown asks for, or null. macOS: Cmd (Meta), never Ctrl; Alt disqualifies. */
export function matchShortcut(e: Pick<KeyboardEvent, "key" | "ctrlKey" | "shiftKey" | "altKey" | "metaKey">): ShortcutAction | null {
  if (e.key === "Escape") return e.ctrlKey || e.shiftKey || e.altKey || e.metaKey ? null : "dismiss";
  if (!e.metaKey || e.altKey || e.ctrlKey) return null;
  const k = e.key.toLowerCase();
  if (e.shiftKey) return k === "s" ? "startStop" : k === "c" ? "copyForEmail" : null;
  if (k === ",") return "settings";
  if (k === "w") return "close";
  const view = VIEW_KEYS[k];
  return view ? `view:${view}` : null;
}

type ShortcutId = "copyForEmail";
const handlers: Partial<Record<ShortcutId, () => void>> = {};

/** Registers (or, with null, clears) the handler of a view-owned shortcut while mounted. */
export function useShortcut(id: ShortcutId, handler: (() => void) | null): void {
  useEffect(() => {
    if (!handler) return;
    handlers[id] = handler;
    return () => {
      if (handlers[id] === handler) delete handlers[id];
    };
  }, [id, handler]);
}

/** Runs the registered handler; false when none is registered. */
export function runShortcut(id: ShortcutId): boolean {
  const handler = handlers[id];
  if (!handler) return false;
  handler();
  return true;
}

const NON_TEXT_INPUTS = new Set(["button", "checkbox", "radio", "submit", "reset", "range", "file", "image", "color"]);

/** True where typing should keep its keys: text inputs, textareas, selects, contenteditable. */
export function isTextEntry(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) return true;
  if (target instanceof HTMLInputElement) return !NON_TEXT_INPUTS.has(target.type);
  const editable = target.getAttribute("contenteditable");
  return editable !== null && editable !== "false";
}
