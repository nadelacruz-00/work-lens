// Typed wrappers over the Rust commands (snake_case names; Tauri maps the
// camelCase argument keys to the Rust parameters). Each rejects with the
// command's `CommandError`.
import { call } from "./bridge";
import type {
  ConditionId,
  DayOverview,
  EvidenceView,
  FailedBatchView,
  FeedCursor,
  FeedPageView,
  HeaderInfo,
  LinkId,
  NoticeSnapshot,
  PairingState,
  SessionView,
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
