import { useRef } from "react";
import { copy } from "../copy";
import { Feed } from "../live/Feed";
import { OfflineTaskCard } from "../live/OfflineTaskCard";
import { SessionCard } from "../live/SessionCard";
import { useDayOverview, workspaceMode } from "../live/workspaceMode";
import { useNav } from "../layout/nav";
import { StudioRail } from "../studio/StudioRail";
import { useSessionView } from "../state/session";

/**
 * Recording: session 320 px | feed | studio rail 280 px, the offline task
 * card under the session card. Reviewing: studio | session card, the
 * timeline strip under them. Stacked (below 1100 px): one column in rank
 * order.
 */
export function LiveWorkspace() {
  const session = useSessionView();
  const { mode: layout } = useNav();
  const overview = useDayOverview(session?.rev ?? null);
  const taskRef = useRef<HTMLInputElement>(null);
  const mode = session ? workspaceMode(session, overview?.hasDraft ?? false) : "recording";
  const stacked = layout === "stacked";
  const rail = (
    <StudioRail mode={mode} yesterday={overview?.yesterday ?? null} onAddTask={() => taskRef.current?.focus()} />
  );
  const grid = stacked
    ? "grid-cols-1"
    : mode === "recording"
      ? "grid-cols-[320px_minmax(0,1fr)_280px]"
      : "grid-cols-[minmax(0,3fr)_minmax(0,2fr)]";

  return (
    <div className="flex flex-col gap-4">
      <h1 className="sr-only">{copy.shell.views.live}</h1>
      <div data-layout={layout} data-mode={mode} className={`grid items-start gap-6 ${grid}`}>
      {mode === "recording" ? (
        <>
          <div className="flex flex-col gap-4">
            <SessionCard />
            <OfflineTaskCard titleRef={taskRef} />
          </div>
          <Feed />
          {rail}
        </>
      ) : (
        <>
          {rail}
          <div className="flex flex-col gap-4">
            <SessionCard />
            <OfflineTaskCard titleRef={taskRef} />
          </div>
          <div className={stacked ? "" : "col-span-2"}>
            <Feed reviewing />
          </div>
        </>
      )}
      </div>
    </div>
  );
}
