import { useCallback, useEffect, useState } from "react";
import { getOpenRouter } from "../ipc/commands";
import type { OpenRouterView } from "../ipc/types";

type Listener = (view: OpenRouterView) => void;
const listeners = new Set<Listener>();

/** Tells every `useOpenRouter` about a newer view (a save in Settings). */
export function publishOpenRouter(view: OpenRouterView): void {
  for (const l of [...listeners]) l(view);
}

/**
 * The OpenRouter settings (never the key), loaded once and kept current by
 * saves anywhere in the app. `null` until loaded or when the read failed.
 */
export function useOpenRouter(): {
  view: OpenRouterView | null;
  /** The read failed (and no save has filled the view since). */
  failed: boolean;
  reload: () => void;
  publish: (view: OpenRouterView) => void;
} {
  const [view, setView] = useState<OpenRouterView | null>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let active = true;
    const listener: Listener = (next) => active && setView(next);
    listeners.add(listener);
    setFailed(false);
    getOpenRouter()
      .then((v) => {
        // A save that raced the read wins: only fill an empty view.
        if (active) setView((current) => current ?? v);
      })
      .catch(() => active && setFailed(true));
    return () => {
      active = false;
      listeners.delete(listener);
    };
  }, [attempt]);
  const reload = useCallback(() => setAttempt((n) => n + 1), []);
  const publish = useCallback((next: OpenRouterView) => publishOpenRouter(next), []);
  return { view, failed: failed && view === null, reload, publish };
}
