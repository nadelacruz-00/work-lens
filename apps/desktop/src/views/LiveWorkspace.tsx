import { useRef, useState } from "react";
import { copy } from "../copy";
import { useNav } from "../layout/nav";
import { Feed } from "../live/Feed";
import { OfflineTaskCard } from "../live/OfflineTaskCard";
import { SetupSessionCard } from "../live/SetupSessionCard";
import { useDayOverview, workspaceMode } from "../live/workspaceMode";
import { useOpenRouter } from "../state/openrouter";
import { useSessionView } from "../state/session";
import { StudioRail } from "../studio/StudioRail";
import { useLastSummary } from "../studio/useLastSummary";

/**
 * Recording: session 320 px | feed | studio rail 280 px, the offline task
 * card under the session card. Reviewing: studio | session card, the
 * timeline strip under them. Stacked (below 1100 px): one column in rank
 * order. Until the day overview arrives only the session card shows, so the
 * wrong mode never flashes.
 */
export function LiveWorkspace() {
  const session = useSessionView();
  const { mode: layout } = useNav();
  const overview = useDayOverview(session?.rev ?? null);
  // Kept here: the rail remounts when the mode changes.
  const summary = useLastSummary();
  const fallbackModels = useOpenRouter().view?.fallbackModels ?? [];
  const taskRef = useRef<HTMLInputElement>(null);
  const [feedRefresh, setFeedRefresh] = useState(0);
  const heading = <h1 className="sr-only">{copy.shell.views.live}</h1>;

  if (!session || !overview) {
    return (
      <div className="flex max-w-[320px] flex-col gap-4">
        {heading}
        <SetupSessionCard />
      </div>
    );
  }

  const mode = workspaceMode(session, overview.hasDraft);
  const stacked = layout === "stacked";
  const rail = (
    <StudioRail
      mode={mode}
      yesterday={overview.yesterday}
      summary={summary}
      onAddTask={() => taskRef.current?.focus()}
    />
  );
  const left = (
    <div className="flex flex-col gap-4">
      <SetupSessionCard />
      <OfflineTaskCard titleRef={taskRef} onAdded={() => setFeedRefresh((n) => n + 1)} />
    </div>
  );
  const grid = stacked
    ? "grid-cols-1"
    : mode === "recording"
      ? "grid-cols-[320px_minmax(0,1fr)_280px]"
      : "grid-cols-[minmax(0,3fr)_minmax(0,2fr)]";

  return (
    <div className="flex flex-col gap-4">
      {heading}
      <div data-layout={layout} data-mode={mode} className={`grid items-start gap-6 ${grid}`}>
        {mode === "recording" ? (
          <>
            {left}
            <Feed fallbackModels={fallbackModels} refresh={feedRefresh} />
            {rail}
          </>
        ) : (
          <>
            {rail}
            {left}
            <div className={stacked ? "" : "col-span-2"}>
              <Feed reviewing fallbackModels={fallbackModels} refresh={feedRefresh} />
            </div>
          </>
        )}
      </div>
    </div>
  );
}
