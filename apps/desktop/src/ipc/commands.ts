// Typed wrappers over the Rust commands (snake_case names; Tauri maps the
// camelCase argument keys to the Rust parameters). Each rejects with the
// command's `CommandError`.
import { call } from "./bridge";
import type {
  BatchProgress,
  ConditionId,
  CopyResult,
  DayOverview,
  EvidenceView,
  FailedBatchView,
  FeedCursor,
  FeedPageView,
  GroupKind,
  HeaderInfo,
  ItemView,
  LinkId,
  NoticeSnapshot,
  PairingState,
  PersonalView,
  SectionView,
  SessionView,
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
