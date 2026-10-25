import { useEffect, useState } from "react";
import { subscribe } from "../ipc/bridge";
import { useMediaQuery } from "./useMediaQuery";

// Rust emits a bare bool; `{ hidden }` is accepted too.
type WindowHidden = boolean | { hidden: boolean };

/** False while the page or the window (hidden to the tray) is hidden, or under
 *  reduced motion, so an all-day session does not keep the compositor busy. */
export function usePulseAllowed(): boolean {
  const reduced = useMediaQuery("(prefers-reduced-motion: reduce)");
  const [pageHidden, setPageHidden] = useState(() => document.hidden);
  const [windowHidden, setWindowHidden] = useState(false);

  useEffect(() => {
    const onVisibility = () => setPageHidden(document.hidden);
    onVisibility();
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, []);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    subscribe<WindowHidden>("window-hidden", (p) => {
      setWindowHidden(typeof p === "boolean" ? p : p.hidden);
    })
      .then((u) => {
        if (cancelled) u();
        else unlisten = u;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  return !reduced && !pageHidden && !windowHidden;
}
