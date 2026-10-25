import { getStatus } from "../ipc/commands";
import type { SessionView } from "../ipc/types";
import { useLatest } from "./latest";

const byRev = (v: SessionView) => v.rev;

/** The session, kept current by `session` events (the higher `rev` wins). */
export function useSessionView(): SessionView | null {
  return useLatest("session", getStatus, byRev);
}
