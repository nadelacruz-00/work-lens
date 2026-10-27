import { useEffect, useRef, useState, type ReactNode } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { SurfaceCard } from "../components/primitives/SurfaceCard";
import { copy } from "../copy";
import { fill, formatDuration, hhmm } from "../format";
import { useNow } from "../hooks/useNow";
import { pauseSession, resumeSession, startSession, stopAndSummarize } from "../ipc/commands";
import type { SessionView } from "../ipc/types";
import { useCommand } from "../notices/NoticeHost";
import { useSessionView } from "../state/session";

const SAFETY_MS = 3000;

/**
 * A command disables its button from the click until it resolves and the next
 * `session` event (rev at least the command's result) arrives, so a
 * double-click is one call. A failed command frees it at once.
 */
function useInFlight(session: SessionView | null) {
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

/** The session's state and its controls. `setupSlot` and `startNotes` hold the key and browser-helper setup (idle only). */
export function SessionCard({ setupSlot, startNotes }: { setupSlot?: ReactNode; startNotes?: ReactNode }) {
  const session = useSessionView();
  const now = useNow(60_000);
  const { busy, run } = useInFlight(session);
  const [menu, setMenu] = useState(false);
  const phase = session?.phase ?? "idle";
  const s = copy.live.session;
  useEffect(() => setMenu(false), [phase]);

  const label =
    phase === "recording"
      ? s.recording
      : phase === "paused"
        ? session?.pausedUntilMs ? fill(s.pausedUntil, { time: hhmm(session.pausedUntilMs) }) : s.paused
        : phase === "summarizing"
          ? s.summarizing
          : s.idle;
  const stopButton = (
    <PillButton variant={phase === "paused" ? "secondary" : "primary"} disabled={busy || phase === "summarizing"} onClick={() => run(stopAndSummarize)}>
      {s.stop}
    </PillButton>
  );
  const pauseAt = (until: number | null) => {
    setMenu(false);
    run(() => pauseSession(until));
  };

  return (
    <SurfaceCard title={s.title}>
      <div className="flex flex-col gap-4">
        <div className="flex items-baseline justify-between gap-3">
          <p className="text-base font-semibold text-text">{label}</p>
          {phase === "recording" && session?.startedAtMs != null && (
            <span className="font-mono text-sm text-text" data-testid="elapsed">
              {formatDuration(now - session.startedAtMs)}
            </span>
          )}
        </div>
        {phase === "idle" && (
          <>
            <PillButton variant="primary" disabled={busy || !session || session.degraded} onClick={() => run(startSession)}>
              {s.start}
            </PillButton>
            {session?.degraded && <p className="text-sm text-coral-ink">{s.degradedStart}</p>}
            {startNotes}
          </>
        )}
        {(phase === "recording" || phase === "summarizing") && (
          <div className="flex flex-wrap gap-2">
            {stopButton}
            <div className="relative">
              <PillButton
                variant="secondary"
                aria-haspopup="menu"
                aria-expanded={menu}
                disabled={busy || phase === "summarizing"}
                onClick={() => setMenu((m) => !m)}
              >
                {s.pause} {"▾"}
              </PillButton>
              {menu && (
                <ul
                  role="menu"
                  aria-label={s.pauseMenu}
                  className="absolute left-0 top-full z-10 mt-1 min-w-48 list-none rounded-input border border-hairline bg-surface p-1"
                  onKeyDown={(e) => e.key === "Escape" && setMenu(false)}
                >
                  {[
                    [s.pause, null],
                    [s.pauseFor15, 15 * 60_000],
                    [s.pauseFor1h, 60 * 60_000],
                  ].map(([text, ms]) => (
                    <li key={text as string} role="none">
                      <button
                        type="button"
                        role="menuitem"
                        className="wl-focus w-full rounded-input px-3 py-2 text-left text-sm text-text"
                        onClick={() => pauseAt(ms === null ? null : Date.now() + (ms as number))}
                      >
                        {text}
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>
        )}
        {phase === "paused" && (
          <div className="flex flex-wrap gap-2">
            <PillButton variant="primary" disabled={busy} onClick={() => run(resumeSession)}>
              {s.resume}
            </PillButton>
            {stopButton}
          </div>
        )}
        {setupSlot}
      </div>
    </SurfaceCard>
  );
}
