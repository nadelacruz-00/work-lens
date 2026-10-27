import { EmptyState } from "../components/EmptyState";
import { useEffect, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { fill, hhmm } from "../format";
import { cancelSummary, startSession, summaryProgress } from "../ipc/commands";
import type { BatchProgress, SummaryEvent, YesterdayLine } from "../ipc/types";
import type { WorkspaceMode } from "../live/workspaceMode";
import { useInFlight } from "../live/useInFlight";
import { useCommand } from "../notices/NoticeHost";
import { useSessionView } from "../state/session";
import { FailedSummaryNotice, ReportStudio } from "./ReportStudio";

const POLL_MS = 1000;

/** "Summarising · batch k of n", polled every second, with [Cancel]. */
function SummaryProgress() {
  const p = copy.studio.progress;
  const session = useSessionView();
  const command = useCommand();
  const { busy, run } = useInFlight(session);
  const [progress, setProgress] = useState<BatchProgress | null>(null);
  useEffect(() => {
    let active = true;
    const poll = () => {
      void command(summaryProgress()).then((v) => {
        if (active && v !== undefined) setProgress(v);
      });
    };
    poll();
    const t = setInterval(poll, POLL_MS);
    return () => {
      active = false;
      clearInterval(t);
    };
  }, [command]);
  const line =
    progress === null
      ? copy.live.session.summarizing
      : progress.resolved >= progress.total
        ? p.writing
        : fill(p.batch, { resolved: progress.resolved, total: progress.total });
  return (
    <div className="flex flex-col gap-2">
      <p aria-live="polite" className="font-mono text-sm text-text">
        {line}
      </p>
      <div>
        <PillButton variant="secondary" disabled={busy} onClick={() => void run(cancelSummary)}>
          {p.cancel}
        </PillButton>
      </div>
    </div>
  );
}

/**
 * The studio column. Summarising: the batch progress with Cancel. Reviewing
 * mode: the Report Studio. Recording mode: a note while recording, or the
 * empty state while idle with no draft (with the failed-summary notice when
 * pass 2 just failed).
 */
export function StudioRail({
  mode,
  yesterday = null,
  onAddTask,
  summary = null,
}: {
  mode: WorkspaceMode;
  yesterday?: YesterdayLine | null;
  onAddTask?: () => void;
  /** The last `summary` event (kept by the workspace, which outlives the rail). */
  summary?: SummaryEvent | null;
}) {
  const session = useSessionView();
  const { busy, run } = useInFlight(session);
  const r = copy.live.rail;
  const phase = session?.phase;
  const idle = phase === "idle";
  return (
    <aside aria-label={r.label} className="flex min-w-0 flex-col gap-3">
      {phase === "summarizing" && <SummaryProgress />}
      {phase !== "summarizing" && mode === "reviewing" && <ReportStudio summary={summary} />}
      {mode === "recording" && !idle && phase !== "summarizing" && <p className="text-sm text-muted">{r.recording}</p>}
      {mode === "recording" && idle && (
        <>
          {/* No draft to show a run on: the summary event moves the workspace on. */}
          <FailedSummaryNotice summary={summary} onRetried={() => undefined} />
          <EmptyState
            headline={r.emptyTitle}
            body={r.emptyBody}
            actions={
              <>
                <PillButton variant="primary" disabled={busy || !session || session.degraded} onClick={() => run(startSession)}>
                  {copy.live.session.start}
                </PillButton>
                <PillButton variant="secondary" onClick={onAddTask}>
                  {r.addTask}
                </PillButton>
              </>
            }
            mono={
              yesterday
                ? fill(yesterday.projects === 1 ? r.yesterdayOne : r.yesterday, {
                    time: hhmm(yesterday.finalizedAtMs),
                    n: yesterday.projects,
                  })
                : undefined
            }
          />
        </>
      )}
    </aside>
  );
}
