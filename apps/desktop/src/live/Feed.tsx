import { EmptyState } from "../components/EmptyState";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { useNow } from "../hooks/useNow";
import { subscribe } from "../ipc/bridge";
import { getFailedBatches, getFeed } from "../ipc/commands";
import type { FailedBatchView, FeedCursor, FeedPageView } from "../ipc/types";
import { useSessionView } from "../state/session";
import { FailedBatchNotice } from "./FailedBatchNotice";
import { FeedRow } from "./FeedRow";
import { TimelineStrip } from "./TimelineStrip";

const REFRESH_MS = 5000;

/**
 * Today's activity: one page of at most 200 rows (the page bound is the
 * virtualisation), "Show earlier" replaces it with the next older page and
 * "Show newer" goes back. Refreshed every 5 s while recording and on every
 * `summary` event. In reviewing mode a timeline strip stands in for the list
 * until it is expanded. `fallbackModels` (from the settings) decides whether a
 * failed batch offers "Use fallback model".
 */
export function Feed({
  reviewing = false,
  fallbackModels = [],
  refresh = 0,
}: {
  reviewing?: boolean;
  fallbackModels?: string[];
  /** Bump to reload now: goes back to the newest page. */
  refresh?: number;
}) {
  const session = useSessionView();
  const recording = session?.phase === "recording";
  const now = useNow(REFRESH_MS);
  // The cursor of each page after the first; the last one is current.
  const [cursors, setCursors] = useState<FeedCursor[]>([]);
  const listId = useId();
  const [page, setPage] = useState<FeedPageView | null>(null);
  const [failed, setFailed] = useState<FailedBatchView[]>([]);
  const [expanded, setExpanded] = useState(false);
  const before = cursors.at(-1) ?? null;
  const latest = useRef(0);

  const load = useCallback(() => {
    const id = ++latest.current;
    getFeed(before)
      .then((p) => {
        if (id === latest.current) setPage(p);
      })
      .catch(() => undefined);
    getFailedBatches()
      .then((b) => {
        if (id === latest.current) setFailed(b);
      })
      .catch(() => undefined);
  }, [before]);
  const loadRef = useRef(load);
  loadRef.current = load;

  useEffect(load, [load]);
  const seenRefresh = useRef(refresh);
  const pagedRef = useRef(false);
  pagedRef.current = cursors.length > 0;
  useEffect(() => {
    if (refresh === seenRefresh.current) return;
    seenRefresh.current = refresh;
    // Off the first page, resetting the cursor reloads; on it, reload directly.
    if (pagedRef.current) setCursors([]);
    else loadRef.current();
  }, [refresh]);
  useEffect(() => {
    if (!recording) return;
    const timer = setInterval(() => loadRef.current(), REFRESH_MS);
    return () => clearInterval(timer);
  }, [recording]);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    subscribe("summary", () => loadRef.current())
      .then((un) => {
        if (active) unlisten = un;
        else un();
      })
      .catch(() => undefined);
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  const rows = page?.rows ?? [];
  const older = page?.cursor ?? null;
  const showList = !reviewing || expanded;
  return (
    <section aria-label={copy.feed.label} className="flex min-w-0 flex-col gap-3">
      {failed.map((b) => (
        <FailedBatchNotice key={b.batchId} batch={b} fallbackModels={fallbackModels} onDone={load} />
      ))}
      {reviewing && rows.length > 0 && (
        <TimelineStrip rows={rows} now={now} expanded={expanded} controls={listId} onToggle={() => setExpanded((e) => !e)} />
      )}
      {showList &&
        (rows.length > 0 ? (
          <ul id={listId} role="list" className="m-0 list-none p-0">
            {rows.map((r) => (
              <FeedRow key={`${r.kind}-${r.eventId}`} row={r} now={now} />
            ))}
          </ul>
        ) : (
          page && <EmptyState variant="line" headline={copy.feed.empty} />
        ))}
      {showList && (
        <div className="flex gap-3">
          {cursors.length > 0 && (
            <PillButton variant="quiet" onClick={() => setCursors((c) => c.slice(0, -1))}>
              {copy.feed.showNewer}
            </PillButton>
          )}
          {page?.hasEarlier && older && (
            <PillButton variant="quiet" onClick={() => setCursors((c) => [...c, older])}>
              {copy.feed.showEarlier}
            </PillButton>
          )}
        </div>
      )}
    </section>
  );
}
