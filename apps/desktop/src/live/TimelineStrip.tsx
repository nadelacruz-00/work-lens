import { copy } from "../copy";
import { fill, formatDuration } from "../format";
import type { FeedRowView } from "../ipc/types";

const TONE: Record<FeedRowView["kind"], string> = {
  captured: "bg-sage",
  visible: "bg-hairline",
  hidden: "bg-muted",
  away: "wl-stripes",
  manual: "bg-marigold",
};

/**
 * Reviewing mode: one bar of the page's rows, oldest on the left, each sized by
 * its duration. The bar is the button that expands the full feed (`controls` is
 * the list's id); its name is fixed and `aria-expanded` carries the state. A
 * visually hidden sentence gives the day's composition in words.
 */
export function TimelineStrip({
  rows,
  now,
  expanded,
  controls,
  onToggle,
}: {
  rows: FeedRowView[];
  now: number;
  expanded: boolean;
  controls: string;
  onToggle: () => void;
}) {
  const t = copy.feed.timeline;
  const total: Record<FeedRowView["kind"], number> = { captured: 0, visible: 0, hidden: 0, away: 0, manual: 0 };
  for (const r of rows) total[r.kind] += Math.max(0, (r.endedAtMs ?? now) - r.startedAtMs);
  const summary = fill(t.summary, {
    captured: formatDuration(total.captured),
    visible: formatDuration(total.visible),
    hidden: formatDuration(total.hidden),
    away: formatDuration(total.away),
    manual: formatDuration(total.manual),
  });
  return (
    <div>
      <button
        type="button"
        aria-expanded={expanded}
        aria-controls={controls}
        aria-label={t.label}
        onClick={onToggle}
        className="wl-focus flex h-4 w-full overflow-hidden rounded-full border border-hairline bg-surface"
      >
        {[...rows].reverse().map((r) => (
          <span
            key={`${r.eventId}-${r.kind}`}
            aria-hidden="true"
            className={`h-full ${TONE[r.kind]}`}
            style={{ flexGrow: Math.max(1, (r.endedAtMs ?? now) - r.startedAtMs), flexBasis: 0 }}
          />
        ))}
      </button>
      <p className="sr-only">{summary}</p>
    </div>
  );
}
