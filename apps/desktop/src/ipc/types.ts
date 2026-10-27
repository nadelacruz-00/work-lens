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
  | "unsupported_browser"
  | "helper"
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

// Report Studio (commands/studio.rs).

export type ViewKind = "client" | "personal";
export type GroupKind = "status" | "project";

export interface ItemView {
  text: string;
  projectId: number | null;
}

export interface ProjectRef {
  id: number;
  name: string;
}

export interface DraftView {
  id: number;
  createdAtMs: number;
  finalizedAtMs: number | null;
  done: ItemView[];
  inProgress: ItemView[];
  upNext: ItemView[];
  /** Every project, by id. */
  projects: ProjectRef[];
}

export interface YesterdayRefView {
  text: string;
  source: "override" | "finalized";
  /** Set when the source is the finalized report. */
  finalizedAtMs: number | null;
}

export interface SessionSpan {
  id: number;
  startedAtMs: number;
  endedAtMs: number | null;
}

export interface StudioView {
  /** YYYY-MM-DD, local. */
  day: string;
  /** Today's latest draft. */
  draft: DraftView | null;
  regenerating: boolean;
  yesterdayRef: YesterdayRefView | null;
  /** Today's recording sessions, oldest first (Merge Day). */
  sessions: SessionSpan[];
}

export interface SectionView {
  heading: string;
  bullets: string[];
}

export interface PersonalProjectView {
  /** null for Unassigned. */
  id: number | null;
  name: string;
  minutes: number;
  /** Whole percent of the work minutes. */
  percent: number;
}

export interface PersonalView {
  projects: PersonalProjectView[];
  unassignedTitles: string[];
  hiddenMinutes: number;
  awayMinutes: number;
  workMinutes: number;
}

export interface CopyResult {
  copied: boolean;
  /** The plain text to copy by hand when the clipboard failed. */
  text: string | null;
}

export interface BatchProgress {
  resolved: number;
  total: number;
}

// Privacy & Browser Rules (commands/privacy.rs, helper.rs).

export interface HelperBrowser {
  family: string;
  state: "installed" | "missing" | "outdated";
  /** When outdated: "hostVersion" or "manifest". */
  reason?: string | null;
}

/** `worklens browser-helper status --json`. */
export interface HelperStatus {
  appVersion: string;
  /** null when no runnable host is installed. */
  hostVersion: string | null;
  browsers: HelperBrowser[];
}

export type RuleKind = "url" | "title" | "app";
export type RuleMode = "substring" | "glob" | "regex";

export interface RuleRowView {
  id: number;
  pattern: string;
  kind: RuleKind;
  mode: RuleMode;
  projectId: number;
  project: string;
}

export type ProjectChoice = { existing: number } | { new: string };

export interface HiddenAppView {
  /** What Unhide sends back. */
  wmClass: string;
  /** The app's display label (as the picker's toast names it). */
  label: string;
}

/** Everything but the helper status (`getHelperStatus`, read on its own). */
export interface PrivacyView {
  pairing: PairingState;
  /** The hidden apps; null when the GNOME extension is unavailable. */
  hiddenApps: HiddenAppView[] | null;
  rules: RuleRowView[];
  /** The projects a rule can point at. */
  projects: ProjectRef[];
  neverInclude: string[];
}

// Settings (commands/settings.rs).

/** Never carries the key. */
export interface OpenRouterView {
  hasKey: boolean;
  keyVerified: boolean;
  model: string;
  fallbackModels: string[];
}

export type KeyTest =
  | { result: "works"; usageUsd: number; limitUsd: number | null }
  | { result: "rejected" }
  | { result: "unreachable" };

export interface CaptureSettingsView {
  /** Frame scale, percent. */
  scale: number;
  /** JPEG quality. */
  quality: number;
  /** Capture cadence, seconds. */
  periodS: number;
  /** Idle threshold, minutes; null when the GNOME extension is unavailable. */
  idleMinutes: number | null;
}

// First-run checklist (commands/setup.rs).

export type ExtensionState = "connected" | "missing" | "not_paired" | "too_old" | "unsupported";

export interface SetupBrowser {
  family: string;
  manifestInstalled: boolean;
  hostConnected: boolean;
  requested: boolean;
}

export interface SetupState {
  hasKey: boolean;
  keyVerified: boolean;
  extension: ExtensionState;
  /** The interface the app needs while `extension` is "too_old" (null when unknown). */
  extensionNeed: number | null;
  /** Null when the CLI wasn't asked, is missing or didn't answer. */
  helper: HelperStatus | null;
  browsers: SetupBrowser[];
  approvedCount: number;
}

export type ChartRange = "week" | "month" | "year";

export interface CostBar {
  label: string;
  usd: number;
}

export interface CostRowView {
  kind: "recording" | "summary";
  id: number;
  startedAtMs: number;
  endedAtMs: number | null;
  calls: number;
  usd: number;
  unknownCostCalls: number;
}

/** The current month's figures, plus the chart bars and table rows of the asked range. */
export interface CostsView {
  monthUsd: number;
  capUsd: number;
  monthTokens: number;
  monthCalls: number;
  unknownCostCalls: number;
  bars: CostBar[];
  rows: CostRowView[];
}

export type GridMode = "week" | "month";

export interface AwayBlockView {
  startMs: number;
  endMs: number;
}

export interface WorkBlockView {
  startMs: number;
  endMs: number;
}

export interface ProjectMinutesView {
  /** `null` for Unassigned. */
  projectId: number | null;
  name: string;
  minutes: number;
}

export interface DaySummaryView {
  /** `YYYY-MM-DD`, local. */
  day: string;
  /** The day's local bounds from the backend's zone. */
  startMs: number;
  endMs: number;
  workMinutes: number;
  hiddenMinutes: number;
  /** Merged work stretches, clipped to the day. */
  work: WorkBlockView[];
  away: AwayBlockView[];
  projects: ProjectMinutesView[];
}

export interface OverworkView {
  kind: "week" | "day";
  minutes: number;
  /** `YYYY-MM-DD` of the long day; `null` for a week. */
  day: string | null;
}

/** The anchor's week or month: per-day figures, the week's total against capacity, the notice and project totals. */
export interface CalendarView {
  mode: GridMode;
  /** Today, `YYYY-MM-DD` local. */
  today: string;
  days: DaySummaryView[];
  weekMinutes: number;
  capacityHours: number;
  overwork: OverworkView | null;
  projects: ProjectMinutesView[];
}

/** core `CountersSnapshot` (snake_case keys, as Rust names them). */
export interface CountersSnapshot {
  frames_captured: number;
  frames_skipped: number;
  frames_deduped: number;
  frames_spilled: number;
  frames_purged: number;
  batches_ok: number;
  batches_failed: number;
  batches_permanent: number;
  gate_allowed: number;
  gate_denied: number;
  gate_timeout: number;
  helper_connects: number;
  extension_relinks: number;
  keystore_pauses: number;
}

/** One of the last warn/error events, redacted when it was recorded. */
export interface ErrorRecord {
  /** RFC 3339 UTC. */
  ts: string;
  code: string;
  message: string;
  error: string | null;
}

export interface ComponentsView {
  extension: "connected" | "missing" | "not_paired" | "too_old" | "unsupported";
  /** The interface this build speaks; null off GNOME. */
  extensionInterface: number | null;
  /** What a too-old extension reported. */
  extensionFound: number | null;
  helper: "connected" | "outdated" | "not_connected" | "no_listener";
  helperBrowsers: string[];
  keystore: "ok" | "locked";
  disk: "ok" | "full";
  schema: number;
}

/** Settings > Diagnostics in one read; errors newest first, at most 20. */
export interface DiagnosticsView {
  appVersion: string;
  counters: CountersSnapshot;
  errors: ErrorRecord[];
  components: ComponentsView;
}
