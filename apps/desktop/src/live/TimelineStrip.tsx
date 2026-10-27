import { copy } from "../copy";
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
 * its duration. The bar is the button that expands the full feed.
 */
export function TimelineStrip({
  rows,
  now,
  expanded,
  onToggle,
}: {
  rows: FeedRowView[];
  now: number;
  expanded: boolean;
  onToggle: () => void;
}) {
  const t = copy.feed.timeline;
  const label = expanded ? t.collapse : t.expand;
  return (
    <button
      type="button"
      aria-expanded={expanded}
      aria-label={label}
      title={t.label}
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
  );
}
