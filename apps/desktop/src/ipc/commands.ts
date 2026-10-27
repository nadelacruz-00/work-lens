// Typed wrappers over the Rust commands (snake_case names; Tauri maps the
// camelCase argument keys to the Rust parameters). Each rejects with the
// command's `CommandError`.
import { call } from "./bridge";
import type {
  BatchProgress,
  CalendarView,
  CaptureSettingsView,
  ChartRange,
  ConditionId,
  CostsView,
  CopyResult,
  DayOverview,
  DiagnosticsView,
  EvidenceView,
  FailedBatchView,
  FeedCursor,
  FeedPageView,
  GridMode,
  GroupKind,
  HeaderInfo,
  HelperStatus,
  HiddenAppView,
  ItemView,
  LinkId,
  KeyTest,
  NoticeSnapshot,
  OpenRouterView,
  PairingState,
  PersonalView,
  PrivacyView,
  ProjectChoice,
  RuleKind,
  RuleMode,
  RuleRowView,
  SectionView,
  SessionView,
  SetupState,
  StudioView,
  ViewKind,
} from "./types";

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

export const getNotices = (): Promise<NoticeSnapshot> => call<NoticeSnapshot>("get_notices");
/** Only `frames_lost` can be dismissed. */
export const dismissNotice = (id: ConditionId): Promise<void> =>
  call<void>("dismiss_notice", { id });
/** The notice bar's one action (probe, recheck, relink, retry). */
export const noticeAction = (id: ConditionId): Promise<void> => call<void>("notice_action", { id });
/** Resolves with the number of batches discarded. */
export const discardSpilled = (): Promise<number> => call<number>("discard_spilled");
/** Opens a fixed, compiled-in URL; the webview never passes one. */
export const openLink = (id: LinkId): Promise<void> => call<void>("open_link", { id });
/** Shuts the session down (rows closed, frames spilled encrypted), then exits. */
export const quitApp = (): Promise<void> => call<void>("quit_app");

/** One page (at most 200 rows) of today's feed, newest first; `before` is the previous page's cursor. */
export const getFeed = (before: FeedCursor | null): Promise<FeedPageView> =>
  call<FeedPageView>("get_feed", { beforeMs: before?.beforeMs ?? null, beforeId: before?.beforeId ?? null });
export const getEvidence = (): Promise<EvidenceView> => call<EvidenceView>("get_evidence");
export const getFailedBatches = (): Promise<FailedBatchView[]> =>
  call<FailedBatchView[]>("get_failed_batches");
/** Retry on one "Batch N" notice: that batch only. Resolves with the batches sent (0 or 1). */
export const retryBatch = (batchId: number): Promise<number> => call<number>("retry_batch", { batchId });
/** The same, trying the first fallback model for that send. */
export const retryBatchWithFallback = (batchId: number): Promise<number> =>
  call<number>("retry_batch_with_fallback", { batchId });
/** Discards one batch's waiting frames; resolves with the frames discarded. */
export const discardBatch = (batchId: number): Promise<number> => call<number>("discard_batch", { batchId });

/** An offline task of `minutes` placed today, starting now. Rejects with a `validation` error carrying the inline copy. */
export const addManualTask = (title: string, minutes: number): Promise<number> =>
  call<number>("add_manual_task", { title, minutes });
export const getDayOverview = (): Promise<DayOverview> => call<DayOverview>("get_day_overview");

// Report Studio.
export const getStudio = (): Promise<StudioView> => call<StudioView>("get_studio");
/** The Client view's sections; plain strings for text nodes. */
export const getClientSections = (draftId: number, group: GroupKind): Promise<SectionView[]> =>
  call<SectionView[]>("get_client_sections", { draftId, group });
export const getPersonal = (draftId: number): Promise<PersonalView> => call<PersonalView>("get_personal", { draftId });
export const saveDraft = (draftId: number, done: ItemView[], inProgress: ItemView[], upNext: ItemView[]): Promise<void> =>
  call<void>("save_draft", { draftId, done, inProgress, upNext });
/** Pass 2 again on today; `sessions` is the Merge Day choice (null: every session). */
export const regenerate = (sessions: number[] | null): Promise<void> => call<void>("regenerate", { sessions });
export const cancelRegenerate = (): Promise<void> => call<void>("cancel_regenerate");
export const setYesterdayRef = (text: string): Promise<void> => call<void>("set_yesterday_ref", { text });
export const resetYesterdayRef = (): Promise<void> => call<void>("reset_yesterday_ref");
/** Rust writes the clipboard; `copied: false` carries the text for the fallback panel. */
export const copyForEmail = (draftId: number, view: ViewKind, group: GroupKind): Promise<CopyResult> =>
  call<CopyResult>("copy_for_email", { draftId, view, group });
export const exportMarkdown = (draftId: number, view: ViewKind, group: GroupKind, path: string): Promise<void> =>
  call<void>("export_markdown", { draftId, view, group, path });
export const markAsSent = (draftId: number): Promise<void> => call<void>("mark_as_sent", { draftId });
export const unmarkToday = (): Promise<void> => call<void>("unmark_today");
/** Null unless summarising. */
export const summaryProgress = (): Promise<BatchProgress | null> => call<BatchProgress | null>("summary_progress");
export const assignTitle = (title: string, projectId: number): Promise<void> =>
  call<void>("assign_title", { title, projectId });

// Privacy & Browser Rules.
export const getPrivacy = (): Promise<PrivacyView> => call<PrivacyView>("get_privacy");
/** `worklens browser-helper status --json`; null when the CLI is missing or didn't answer. */
export const getHelperStatus = (): Promise<HelperStatus | null> => call<HelperStatus | null>("get_helper_status");
/** Rejects with `unsupported_browser` for a browser WorkLens doesn't support. */
export const approveProfile = (id: number): Promise<PairingState> => call<PairingState>("approve_profile", { id });
export const ignoreProfile = (id: number): Promise<PairingState> => call<PairingState>("ignore_profile", { id });
export const revokeProfile = (id: number): Promise<PairingState> => call<PairingState>("revoke_profile", { id });
/** Runs `worklens browser-helper install`, then resolves with the new status. */
export const installBrowserHelper = (): Promise<HelperStatus> => call<HelperStatus>("install_browser_helper");
/** The Shell's window picker; resolves with the hidden app's label, or null when nothing was picked. */
export const pickWindowToHide = (): Promise<string | null> => call<string | null>("pick_window_to_hide");
/** Resolves with the hidden apps as they are now. */
export const unhideApp = (wmClass: string): Promise<HiddenAppView[]> => call<HiddenAppView[]>("unhide_app", { wmClass });
/** Rejects with a `validation` error carrying the inline copy. */
export const addRule = (pattern: string, kind: RuleKind, mode: RuleMode, project: ProjectChoice): Promise<RuleRowView> =>
  call<RuleRowView>("add_rule", { pattern, kind, mode, project });
export const deleteRule = (id: number): Promise<void> => call<void>("delete_rule", { id });
/** Resolves with the lines stored (trimmed, blanks dropped). */
export const setNeverInclude = (lines: string[]): Promise<string[]> => call<string[]>("set_never_include", { lines });

// Settings.
export const getOpenRouter = (): Promise<OpenRouterView> => call<OpenRouterView>("get_openrouter");
/** The key goes to the keyring; the view never carries it. Rejects `validation` (empty) or `keystore` (locked). */
export const setApiKey = (key: string): Promise<OpenRouterView> => call<OpenRouterView>("set_api_key", { key });
export const testKey = (): Promise<KeyTest> => call<KeyTest>("test_key");
export const setModels = (model: string, fallbackModels: string[]): Promise<OpenRouterView> =>
  call<OpenRouterView>("set_models", { model, fallbackModels });
export const getCaptureSettings = (): Promise<CaptureSettingsView> => call<CaptureSettingsView>("get_capture_settings");
/** Rejects `validation` with core's inline copy. */
export const setCaptureSettings = (v: CaptureSettingsView): Promise<CaptureSettingsView> =>
  call<CaptureSettingsView>("set_capture_settings", { v });

/** `includeHelper: false` never runs the CLI (the 5 s extension poll): helper null, browsers empty. */
export const getSetup = (includeHelper: boolean): Promise<SetupState> => call<SetupState>("get_setup", { includeHelper });

/** This month's spend, with the bars and rows of `range`. */
export const getCosts = (range: ChartRange): Promise<CostsView> => call<CostsView>("get_costs", { range });
/** Saves the monthly cap (a `validation` error carries the inline copy) and pauses or resumes recording at once. */
export const setSpendCap = (usd: number): Promise<CostsView> => call<CostsView>("set_spend_cap", { usd });

/** The week or month around `anchor` (a local `YYYY-MM-DD`); rejects `validation` for anything else. */
export const getCalendar = (mode: GridMode, anchor: string): Promise<CalendarView> =>
  call<CalendarView>("get_calendar", { mode, anchor });

/** Counters, the last errors and component status (reads only). */
export const getDiagnostics = (): Promise<DiagnosticsView> => call<DiagnosticsView>("get_diagnostics");
/** Writes the diagnostics bundle to `path`; rejects `validation` for a relative or non-.zip path. */
export const exportDiagnostics = (path: string): Promise<void> => call<void>("export_diagnostics", { path });
