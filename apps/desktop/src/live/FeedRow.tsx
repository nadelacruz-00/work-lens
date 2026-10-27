import { memo } from "react";
import { Chip } from "../components/primitives/Chip";
import { copy } from "../copy";
import { fill, formatDuration, hhmm } from "../format";
import type { FeedRowView, HiddenReasonId } from "../ipc/types";
import { useNav } from "../layout/nav";

/** Where a hidden-reason chip leads in the Privacy view. */
const ANCHOR: Record<HiddenReasonId, string> = {
  no_work_signal: "privacy-profiles",
  not_approved: "privacy-profiles",
  helper_offline: "privacy-profiles",
  hidden_app: "privacy-hidden-apps",
  self: "privacy-hidden-apps",
};

function ReasonChip({ reason }: { reason: HiddenReasonId }) {
  const nav = useNav();
  return (
    <Chip
      tone="neutral"
      onClick={() => nav.go("privacy", ANCHOR[reason])}
      description={reason === "no_work_signal" ? copy.feed.noWorkSignalHelp : undefined}
    >
      {copy.feed.chips[reason]}
    </Chip>
  );
}

const ROW = "flex min-w-0 items-center gap-3 border-b border-hairline py-2 text-sm text-text";
// One ellipsised line; `dir=auto` keeps right-to-left text from reordering the row.
const TEXT = "min-w-0 flex-1 truncate";

/**
 * One feed row. Every string from the DTO is a React text node; hidden and away
 * rows never show a title even if the DTO carried one. `now` ends open rows.
 */
function FeedItem({ row, now }: { row: FeedRowView; now: number }) {
  const duration = formatDuration((row.endedAtMs ?? now) - row.startedAtMs);
  const f = copy.feed;
  switch (row.kind) {
    case "hidden": {
      const app = row.app ?? f.hiddenApp;
      const folded = row.count > 1;
      return (
        <li className={ROW} aria-label={folded ? fill(f.foldedLabel, { count: row.count, app }) : undefined}>
          <span className={`${TEXT} text-muted`}>
            {folded ? fill(f.folded, { app, count: row.count, duration }) : fill(f.hiddenRow, { app, duration })}
          </span>
          {row.reason && <ReasonChip reason={row.reason} />}
        </li>
      );
    }
    case "away":
      return (
        <li className={ROW}>
          <span className={`${TEXT} text-muted`}>{fill(f.away, { duration })}</span>
        </li>
      );
    case "manual":
      return (
        <li className={ROW}>
          <span dir="auto" className={TEXT}>
            {fill(f.manual, { title: row.title ?? "", duration })}
          </span>
        </li>
      );
    default: {
      const label = row.app ?? f.glyphUnknown;
      return (
        <li className={ROW}>
          <span
            aria-hidden="true"
            className="flex size-7 shrink-0 items-center justify-center rounded-full bg-marigold-surface text-xs font-semibold text-text"
          >
            {[...label][0]}
          </span>
          <span className="shrink-0 font-mono text-[13px] text-muted">{hhmm(row.startedAtMs)}</span>
          <span dir="auto" className={TEXT}>
            {row.title ?? row.app ?? ""}
          </span>
          {row.kind === "captured" && <Chip tone="sage">{f.chips.captured}</Chip>}
        </li>
      );
    }
  }
}

const sameRow = (a: FeedRowView, b: FeedRowView) =>
  a.kind === b.kind &&
  a.eventId === b.eventId &&
  a.startedAtMs === b.startedAtMs &&
  a.endedAtMs === b.endedAtMs &&
  a.app === b.app &&
  a.title === b.title &&
  a.reason === b.reason &&
  a.count === b.count;

/**
 * Memoised on the row's fields: a refetch gives new objects with the same
 * data, and only an open row (it ends "now") follows the 5 s clock tick.
 */
export const FeedRow = memo(
  FeedItem,
  (a, b) => sameRow(a.row, b.row) && (a.row.endedAtMs !== null || a.now === b.now),
);
