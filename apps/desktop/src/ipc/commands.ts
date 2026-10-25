// Typed wrappers over the Rust commands (snake_case names; Tauri maps the
// camelCase argument keys to the Rust parameters). Each rejects with the
// command's `CommandError`.
import { call } from "./bridge";
import type { HeaderInfo, PairingState, SessionView } from "./types";

export const getStatus = (): Promise<SessionView> => call<SessionView>("get_status");
export const startSession = (): Promise<SessionView> => call<SessionView>("start_session");
export const pauseSession = (untilMs: number | null): Promise<SessionView> =>
  call<SessionView>("pause_session", { untilMs });
export const resumeSession = (): Promise<SessionView> => call<SessionView>("resume_session");
export const stopAndSummarize = (): Promise<SessionView> =>
  call<SessionView>("stop_and_summarize");
export const cancelSummary = (): Promise<void> => call<void>("cancel_summary");
export const getHeader = (): Promise<HeaderInfo> => call<HeaderInfo>("get_header");
export const getPairingState = (): Promise<PairingState> =>
  call<PairingState>("get_pairing_state");
