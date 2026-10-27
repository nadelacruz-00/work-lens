import { useEffect, useState } from "react";
import { subscribe } from "../ipc/bridge";
import type { SummaryEvent } from "../ipc/types";

/** The last `summary` event (a Stop's or a Regenerate's outcome) since mount; a new object each time. */
export function useLastSummary(): SummaryEvent | null {
  const [summary, setSummary] = useState<SummaryEvent | null>(null);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    subscribe<SummaryEvent>("summary", (e) => {
      if (active) setSummary({ ...e });
    })
      .then((un) => {
        if (active) unlisten = un;
        else un();
      })
      .catch(() => undefined);
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);
  return summary;
}
