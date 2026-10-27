import { useEffect, useState } from "react";
import { subscribe } from "../ipc/bridge";
import { getDayOverview } from "../ipc/commands";
import type { DayOverview, SessionView } from "../ipc/types";

export type WorkspaceMode = "recording" | "reviewing";

/** Reviewing once a session has ended (idle) and today has a draft; otherwise recording. */
export function workspaceMode(view: SessionView, hasDraft: boolean): WorkspaceMode {
  return view.phase === "idle" && hasDraft ? "reviewing" : "recording";
}

/**
 * Today's draft flag and yesterday's line; fetched on mount, on every session
 * change (`rev`) and on every `summary` event. A failed fetch keeps the last value.
 */
export function useDayOverview(rev: number | null): DayOverview | null {
  const [overview, setOverview] = useState<DayOverview | null>(null);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    const load = () => {
      getDayOverview()
        .then((o) => {
          if (active) setOverview(o);
        })
        // A failed load must not hide the workspace: the first one falls back to "no draft".
        .catch(() => {
          if (active) setOverview((cur) => cur ?? { today: "", hasDraft: false, yesterday: null });
        });
    };
    // Registered at once and the first load starts without waiting for it; a
    // `summary` landing mid-load triggers another load.
    subscribe("summary", load)
      .then((un) => {
        if (active) unlisten = un;
        else un();
      })
      .catch(() => undefined);
    load();
    return () => {
      active = false;
      unlisten?.();
    };
  }, [rev]);
  return overview;
}
