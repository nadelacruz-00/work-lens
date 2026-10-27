import type { ConditionId, NoticeChange, NoticePayload, NoticeSnapshot } from "../ipc/types";
import { CONDITION_ORDER, conditionView } from "./conditions";

export { CONDITION_ORDER, conditionView };

export interface ModalRequest {
  id: number;
  title: string;
  body?: string;
  confirmLabel: string;
  cancelLabel: string;
  tone?: "coral";
}

export interface NoticeState {
  seq: Partial<Record<ConditionId, number>>;
  active: Partial<Record<ConditionId, NoticePayload>>;
  toasts: { id: number; text: string }[];
  modals: ModalRequest[];
}

export type NoticeAction =
  | { type: "notice"; change: NoticeChange }
  | { type: "snapshot"; snapshot: NoticeSnapshot }
  | { type: "toast"; id: number; text: string }
  | { type: "toastExpired"; id: number }
  | { type: "modalOpen"; request: ModalRequest }
  | { type: "modalClose"; id: number };

export const initialNoticeState: NoticeState = { seq: {}, active: {}, toasts: [], modals: [] };

/** Applies one entry when it is newer than what the condition last saw. */
function applyEntry(state: NoticeState, change: NoticeChange): NoticeState {
  if (change.seq <= (state.seq[change.id] ?? 0)) return state;
  const active = { ...state.active };
  if (change.active) active[change.id] = change.payload;
  else delete active[change.id];
  return { ...state, seq: { ...state.seq, [change.id]: change.seq }, active };
}

export function noticeReducer(state: NoticeState, action: NoticeAction): NoticeState {
  switch (action.type) {
    case "notice":
      return applyEntry(state, action.change);
    case "snapshot": {
      const { snapshot } = action;
      let next = state;
      for (const entry of snapshot.active) next = applyEntry(next, entry);
      // A condition the snapshot omits is cleared only if the snapshot is newer
      // than the last thing we heard about it (a later clear or set wins).
      const listed = new Set(snapshot.active.map((e) => e.id));
      for (const id of CONDITION_ORDER) {
        if (next.active[id] === undefined || listed.has(id)) continue;
        if (snapshot.seq > (next.seq[id] ?? 0)) {
          const active = { ...next.active };
          delete active[id];
          next = { ...next, seq: { ...next.seq, [id]: snapshot.seq }, active };
        }
      }
      return next;
    }
    case "toast":
      return { ...state, toasts: [...state.toasts, { id: action.id, text: action.text }].slice(-2) };
    case "toastExpired": {
      if (!state.toasts.some((t) => t.id === action.id)) return state;
      return { ...state, toasts: state.toasts.filter((t) => t.id !== action.id) };
    }
    case "modalOpen":
      return { ...state, modals: [...state.modals, action.request] };
    case "modalClose":
      return { ...state, modals: state.modals.filter((m) => m.id !== action.id) };
  }
}

export function topCondition(state: NoticeState): { id: ConditionId; payload: NoticePayload } | null {
  for (const id of CONDITION_ORDER) {
    const payload = state.active[id];
    if (payload !== undefined) return { id, payload };
  }
  return null;
}
