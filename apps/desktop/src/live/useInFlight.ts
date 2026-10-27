import { useEffect, useRef, useState } from "react";
import type { SessionView } from "../ipc/types";
import { useCommand } from "../notices/NoticeHost";

const SAFETY_MS = 3000;

const isView = (v: unknown): v is SessionView =>
  typeof v === "object" && v !== null && typeof (v as { rev?: unknown }).rev === "number";

/**
 * A command disables its button from the click until it resolves and, for a
 * command answering a `SessionView`, the next `session` event (rev at least
 * the command's result) arrives, so a double-click is one call. Any other
 * command frees it once it resolves; a failed command frees it at once.
 * `run` resolves with the command's result (undefined when busy or failed).
 */
export function useInFlight(session: SessionView | null) {
  const command = useCommand();
  const [waitFor, setWaitFor] = useState<number | "pending" | null>(null);
  const rev = session?.rev ?? 0;
  useEffect(() => {
    if (typeof waitFor === "number" && rev >= waitFor) setWaitFor(null);
  }, [rev, waitFor]);
  // A lost event must not leave the buttons dead.
  useEffect(() => {
    if (typeof waitFor !== "number") return;
    const t = setTimeout(() => setWaitFor(null), SAFETY_MS);
    return () => clearTimeout(t);
  }, [waitFor]);
  const busyRef = useRef(false);
  busyRef.current = waitFor !== null;
  const run = <T,>(p: () => Promise<T>): Promise<T | undefined> => {
    if (busyRef.current) return Promise.resolve(undefined);
    busyRef.current = true;
    setWaitFor("pending");
    return command(p())
      .then((v) => {
        setWaitFor(isView(v) ? v.rev : null);
        return v;
      })
      .catch(() => {
        setWaitFor(null);
        return undefined;
      });
  };
  return { busy: waitFor !== null, run };
}
