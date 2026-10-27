import { copy } from "../copy";
import { useNow } from "../hooks/useNow";
import type { SessionView } from "../ipc/types";
import { useSessionView } from "../state/session";
import { StatusDot, type DotTone } from "./primitives/StatusDot";

const HH_MM = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

/** The pill's words and dot for `view` at `now`. */
export function statusText(view: SessionView | null, now: number): { text: string; tone: DotTone; pulse: boolean } {
  const s = copy.header.status;
  if (!view) return { text: s.idle, tone: "sage", pulse: false };
  if (view.linking) return { text: copy.session.linking, tone: "marigold", pulse: false };
  if (view.degraded) return { text: s.degraded, tone: "coral", pulse: false };
  switch (view.phase) {
    case "recording": {
      const elapsed = Math.max(0, now - (view.startedAtMs ?? now));
      const h = Math.floor(elapsed / 3_600_000);
      const m = Math.floor(elapsed / 60_000) % 60;
      return { text: s.recording.replace("{h}", String(h)).replace("{m}", String(m)), tone: "accent", pulse: true };
    }
    case "paused":
      return {
        text: view.pausedUntilMs === null ? s.paused : s.pausedUntil.replace("{time}", HH_MM.format(view.pausedUntilMs)),
        tone: "marigold",
        pulse: false,
      };
    case "summarizing":
      return { text: s.summarizing, tone: "accent", pulse: false };
    default:
      return { text: s.idle, tone: "sage", pulse: false };
  }
}

/** Status dot and phase words. Text only: clicks pass through to the drag region. */
export function StatusPill() {
  const view = useSessionView();
  const now = useNow(15_000);
  const { text, tone, pulse } = statusText(view, now);
  return (
    <span
      data-testid="status-pill"
      className="pointer-events-none inline-flex items-center gap-2 self-start rounded-full border border-hairline bg-surface px-3 py-1 text-sm text-text"
    >
      <StatusDot tone={tone} pulse={pulse} />
      <span>{text}</span>
    </span>
  );
}
