// Mirrors of the Rust DTOs (camelCase, as serde sends them).

export type Phase = "idle" | "recording" | "paused" | "summarizing";

export type CapturePauseReason =
  | "keystore_locked"
  | "spending_cap"
  | "key_missing"
  | "key_rejected"
  | "disk_full";

export type AwayReason = "locked" | "sleep" | "idle";

export interface SessionView {
  rev: number;
  phase: Phase;
  sessionId: number | null;
  startedAtMs: number | null;
  pausedUntilMs: number | null;
  away: AwayReason | null;
  capturePaused: CapturePauseReason[];
  degraded: boolean;
  linking: boolean;
}

/** Declaration order is priority (R19, picking first). */
export type ConditionId =
  | "picking"
  | "keystore_locked"
  | "disk_full"
  | "extension"
  | "helper_outdated"
  | "browser_link"
  | "api_key"
  | "credits_exhausted"
  | "spending_cap"
  | "frames_waiting"
  | "capture_cap"
  | "frames_lost";

export type NoticePayload =
  | { kind: "none" }
  | {
      kind: "extension";
      state: "gone" | "not_paired" | "too_old" | "unsupported";
      need: number | null;
      found: number | null;
    }
  | { kind: "apiKey"; state: "missing" | "rejected" }
  | { kind: "framesWaiting"; count: number }
  | { kind: "framesLost"; from: string; to: string; cause: "crash" | "encryption" };

export interface NoticeChange {
  seq: number;
  id: ConditionId;
  active: boolean;
  payload: NoticePayload;
}

export interface NoticeSnapshot {
  seq: number;
  active: NoticeChange[];
}

export interface ProfileView {
  id: number;
  browser: string;
  name: string;
  firstSeenMs: number;
  /** The approved profile approving this one would replace. */
  supersedes: number | null;
  supported: boolean;
}

export interface PairingState {
  version: number;
  pending: ProfileView[];
  approved: ProfileView[];
  ignored: ProfileView[];
  connectedBrowsers: string[];
  wrongBrowser: string[];
}

export interface SummaryEvent {
  source: "stop" | "regenerate";
  outcome: "drafted" | "nothing" | "failed" | "cancelled";
  draftId: number | null;
  /** The LLM error code when failed, e.g. "unauthorized". */
  error: string | null;
}

export interface HeaderInfo {
  costTodayUsd: number;
  tokensToday: number;
  unknownCostCalls: number;
  /** YYYY-MM-DD, local. */
  today: string;
}

export type CommandErrorCode =
  | "invalid_transition"
  | "degraded"
  | "store"
  | "disk_full"
  | "pairing"
  | "keystore"
  | "platform"
  | "validation"
  | "clipboard"
  | "io"
  | "internal";

export interface CommandError {
  code: CommandErrorCode;
  message: string;
}

export type LinkId = "openrouter_credits" | "openrouter_keys" | "extension_release";

export type HiddenReasonId = "no_work_signal" | "not_approved" | "hidden_app" | "helper_offline" | "self";
/** In the order of `fixtures/ipc/hidden_reasons.json` (a test keeps them equal). */
export const HIDDEN_REASONS: HiddenReasonId[] = [
  "no_work_signal",
  "not_approved",
  "hidden_app",
  "helper_offline",
  "self",
];

export interface FeedRowView {
  kind: "captured" | "visible" | "hidden" | "away" | "manual";
  eventId: number;
  startedAtMs: number;
  endedAtMs: number | null;
  /** The app's display label; hidden and away rows carry none. */
  app: string | null;
  title: string | null;
  reason: HiddenReasonId | null;
  /** Hidden rows folded into this one. */
  count: number;
}

/** Where the next older page starts: pass it back to `getFeed`. */
export interface FeedCursor {
  beforeMs: number;
  beforeId: number;
}

export interface FeedPageView {
  rows: FeedRowView[];
  hasEarlier: boolean;
  /** Set when `hasEarlier`. */
  cursor: FeedCursor | null;
}

export type EvidenceView =
  | { kind: "nothing" }
  | { kind: "waiting" }
  | { kind: "captured"; atMs: number; app: string | null; profile: string | null }
  | { kind: "hidden"; reason: HiddenReasonId }
  | { kind: "away"; sinceMs: number }
  | { kind: "paused"; reason: CapturePauseReason };

export interface FailedBatchView {
  batchId: number;
  ordinal: number;
  frames: number;
}

export interface YesterdayLine {
  finalizedAtMs: number;
  /** Distinct projects across the finalized report's items. */
  projects: number;
}

export interface DayOverview {
  /** YYYY-MM-DD, local. */
  today: string;
  hasDraft: boolean;
  yesterday: YesterdayLine | null;
}
