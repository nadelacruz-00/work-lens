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
export function useOpenRouter(): { view: OpenRouterView | null; publish: (view: OpenRouterView) => void } {
  const [view, setView] = useState<OpenRouterView | null>(null);
  useEffect(() => {
    let active = true;
    const listener: Listener = (next) => active && setView(next);
    listeners.add(listener);
    getOpenRouter()
      .then((v) => {
        // A save that raced the read wins: only fill an empty view.
        if (active) setView((current) => current ?? v);
      })
      .catch(() => undefined);
    return () => {
      active = false;
      listeners.delete(listener);
    };
  }, []);
  const publish = useCallback((next: OpenRouterView) => publishOpenRouter(next), []);
  return { view, publish };
}
