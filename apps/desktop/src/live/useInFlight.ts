import { useEffect, useRef, useState } from "react";
import type { SessionView } from "../ipc/types";
import { useCommand } from "../notices/NoticeHost";

const SAFETY_MS = 3000;

/**
 * A command disables its button from the click until it resolves and the next
 * `session` event (rev at least the command's result) arrives, so a
 * double-click is one call. A failed command frees it at once.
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
  const run = (p: () => Promise<SessionView>) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setWaitFor("pending");
    command(p())
      .then((v) => setWaitFor(v ? v.rev : null))
      .catch(() => setWaitFor(null));
  };
  return { busy: waitFor !== null, run };
}
