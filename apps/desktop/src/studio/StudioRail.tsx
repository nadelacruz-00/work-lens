import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { fill, hhmm } from "../format";
import { startSession } from "../ipc/commands";
import type { YesterdayLine } from "../ipc/types";
import type { WorkspaceMode } from "../live/workspaceMode";
import { useCommand } from "../notices/NoticeHost";
import { useSessionView } from "../state/session";

/**
 * The studio column. Recording mode: a note while recording, or the empty
 * state while idle with no draft. Reviewing mode is filled by the draft editor.
 */
export function StudioRail({
  mode,
  yesterday = null,
  onAddTask,
}: {
  mode: WorkspaceMode;
  yesterday?: YesterdayLine | null;
  onAddTask?: () => void;
}) {
  const session = useSessionView();
  const command = useCommand();
  const r = copy.live.rail;
  const idle = session?.phase === "idle";
  return (
    <aside aria-label={r.label} className="flex min-w-0 flex-col gap-3">
      {mode === "recording" && !idle && <p className="text-sm text-muted">{r.recording}</p>}
      {mode === "recording" && idle && (
        <>
          <h2 className="font-serif text-xl font-semibold text-text">{r.emptyTitle}</h2>
          <p className="text-sm text-text">{r.emptyBody}</p>
          <div className="flex flex-wrap gap-2">
            <PillButton variant="primary" disabled={session.degraded} onClick={() => void command(startSession()).catch(() => undefined)}>
              {copy.live.session.start}
            </PillButton>
            <PillButton variant="secondary" onClick={onAddTask}>
              {r.addTask}
            </PillButton>
          </div>
          {yesterday && (
            <p className="font-mono text-sm text-muted">
              {fill(yesterday.projects === 1 ? r.yesterdayOne : r.yesterday, {
                time: hhmm(yesterday.finalizedAtMs),
                n: yesterday.projects,
              })}
            </p>
          )}
        </>
      )}
    </aside>
  );
}
