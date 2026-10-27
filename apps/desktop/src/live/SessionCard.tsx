import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { SurfaceCard } from "../components/primitives/SurfaceCard";
import { copy } from "../copy";
import { fill, formatDuration, hhmm } from "../format";
import { useNow } from "../hooks/useNow";
import { pauseSession, resumeSession, startSession, stopAndSummarize } from "../ipc/commands";
import { useSessionView } from "../state/session";
import { useInFlight } from "./useInFlight";

/** The session's state and its controls. `setupSlot` and `startNotes` hold the key and browser-helper setup (idle only). */
export function SessionCard({ setupSlot, startNotes }: { setupSlot?: ReactNode; startNotes?: ReactNode }) {
  const session = useSessionView();
  const now = useNow(60_000);
  const { busy, run } = useInFlight(session);
  const [menu, setMenu] = useState(false);
  const phase = session?.phase ?? "idle";
  const s = copy.live.session;
  const menuId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const firstItem = useRef<HTMLButtonElement>(null);
  const disclosure = useRef<HTMLDivElement>(null);
  const closeMenu = () => {
    setMenu(false);
    trigger.current?.focus();
  };
  useEffect(() => setMenu(false), [phase]);
  useEffect(() => {
    if (!menu) return;
    firstItem.current?.focus();
    const onDown = (e: MouseEvent) => {
      if (!disclosure.current?.contains(e.target as Node)) setMenu(false);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [menu]);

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
            <div className="relative" ref={disclosure} onKeyDown={(e) => e.key === "Escape" && closeMenu()}>
              <PillButton
                variant="secondary"
                ref={trigger}
                aria-controls={menuId}
                aria-expanded={menu}
                disabled={busy || phase === "summarizing"}
                onClick={() => setMenu((m) => !m)}
              >
                {s.pause} {"▾"}
              </PillButton>
              {menu && (
                <div
                  id={menuId}
                  aria-label={s.pauseMenu}
                  role="group"
                  className="absolute left-0 top-full z-10 mt-1 flex min-w-48 flex-col rounded-input border border-hairline bg-surface p-1"
                >
                  {[
                    [s.pause, null],
                    [s.pauseFor15, 15 * 60_000],
                    [s.pauseFor1h, 60 * 60_000],
                  ].map(([text, ms], i) => (
                    <button
                      key={text as string}
                      type="button"
                      ref={i === 0 ? firstItem : undefined}
                      className="wl-focus w-full rounded-input px-3 py-2 text-left text-sm text-text"
                      onClick={() => pauseAt(ms === null ? null : Date.now() + (ms as number))}
                    >
                      {text}
                    </button>
                  ))}
                </div>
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
