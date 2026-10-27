import { useEffect, useState } from "react";
import { subscribe } from "../ipc/bridge";

/**
 * Subscribes to `event` first, then fetches the snapshot (R16), and keeps
 * whichever value has the higher `order`: an event that beats a slower
 * snapshot is not overwritten by it, and an old event never undoes a newer
 * snapshot. A failed snapshot leaves the value to the next event.
 */
export function useLatest<T>(
  event: string,
  snapshot: () => Promise<T>,
  order: (value: T) => number,
): T | null {
  const [value, setValue] = useState<T | null>(null);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    const accept = (next: T) => {
      if (!active) return;
      setValue((current) => (current !== null && order(current) >= order(next) ? current : next));
    };
    void (async () => {
      try {
        const un = await subscribe<T>(event, accept);
        if (!active) {
          un();
          return;
        }
        unlisten = un;
        accept(await snapshot());
      } catch {
        // The next event brings the state.
      }
    })();
    return () => {
      active = false;
      unlisten?.();
    };
    // `snapshot` and `order` are module-level functions; `event` is fixed.
  }, [event]);
  return value;
}
