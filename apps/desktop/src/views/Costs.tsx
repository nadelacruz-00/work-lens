import { EmptyState } from "../components/EmptyState";
import { useCallback, useEffect, useRef, useState } from "react";
import { Segmented } from "../components/primitives/Segmented";
import { PillButton } from "../components/primitives/PillButton";
import { SurfaceCard } from "../components/primitives/SurfaceCard";
import { CostTable } from "../costs/CostTable";
import { BarChart } from "../costs/BarChart";
import { CapEditor } from "../costs/CapEditor";
import { formatTokens } from "../components/CostPill";
import { copy } from "../copy";
import { fill } from "../format";
import { subscribe } from "../ipc/bridge";
import { getCosts, openLink } from "../ipc/commands";
import type { ChartRange, CostsView } from "../ipc/types";
import { useNav } from "../layout/nav";
import { useCommand } from "../notices/NoticeHost";

const c = copy.costs;
const OPTIONS: { value: ChartRange; label: string }[] = [
  { value: "week", label: c.range.week },
  { value: "month", label: c.range.month },
  { value: "year", label: c.range.year },
];
const SKELETON_HEIGHTS = [38, 62, 24, 80, 46, 70, 30];

const usd = (n: number) => n.toFixed(2);

function Skeleton() {
  return (
    <div data-testid="costs-skeleton" aria-hidden="true" className="flex h-[200px] items-end gap-4 border-b border-hairline px-2 pb-1">
      {SKELETON_HEIGHTS.map((h, i) => (
        <div key={i} data-skeleton-bar className="w-8 rounded-t-[3px] bg-hairline" style={{ height: `${h}%` }} />
      ))}
    </div>
  );
}

/** API Credits & Costs: the month's spend against the cap, the chart, the table and the cap field. */
export function Costs() {
  const command = useCommand();
  const { anchor, goRequest } = useNav();
  const [range, setRange] = useState<ChartRange>("month");
  const [view, setView] = useState<CostsView | null>(null);
  const [failed, setFailed] = useState(false);
  const latest = useRef(0);

  const load = useCallback(
    (which: ChartRange) => {
      const ticket = ++latest.current;
      void getCosts(which)
        .then((v) => {
          if (ticket !== latest.current) return;
          setFailed(false);
          setView(v);
        })
        .catch((e) => {
          if (ticket !== latest.current) return;
          setFailed(true);
          void command(Promise.reject(e));
        });
    },
    [command],
  );
  useEffect(() => load(range), [load, range]);

  // A finished summary changes the figures (and may have hit the cap).
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    subscribe("summary", () => load(range))
      .then((u) => {
        if (active) unlisten = u;
        else u();
      })
      .catch(() => undefined);
    return () => {
      active = false;
      unlisten?.();
    };
  }, [load, range]);

  if (!view) {
    return (
      <div className="flex min-w-0 max-w-[960px] flex-col gap-6">
        <h1 className="sr-only">{copy.shell.views.costs}</h1>
        {failed ? (
          <div className="flex flex-wrap items-center gap-3 text-sm text-text">
            <span>{c.loadFailed}</span>
            <PillButton variant="quiet" className="h-8 px-3" onClick={() => load(range)}>
              {c.retry}
            </PillButton>
          </div>
        ) : (
          <Skeleton />
        )}
      </div>
    );
  }

  const firstRun = view.monthCalls === 0;
  const context = firstRun
    ? fill(c.contextFirstRun, { cap: usd(view.capUsd) })
    : view.monthCalls === 1
      ? fill(c.contextOneRequest, { cap: usd(view.capUsd), tokens: formatTokens(view.monthTokens) })
      : fill(c.context, { cap: usd(view.capUsd), tokens: formatTokens(view.monthTokens), calls: view.monthCalls });
  const bars = firstRun ? [{ label: "", usd: 0 }] : view.bars;

  return (
    <div className="flex min-w-0 max-w-[960px] flex-col gap-6">
      <div className="flex flex-col gap-1">
        <h1 className="font-serif text-5xl font-semibold text-text">{fill(c.headline, { usd: usd(view.monthUsd) })}</h1>
        <p className="font-mono text-[13px] text-muted">{context}</p>
        {view.unknownCostCalls > 0 ? (
          <p className="font-mono text-[13px] text-muted">
            {view.unknownCostCalls === 1 ? c.unknownOne : fill(c.unknown, { n: view.unknownCostCalls })}
          </p>
        ) : null}
      </div>
      <SurfaceCard>
        <div className="flex min-w-0 flex-col gap-4">
          <Segmented label={c.range.label} options={OPTIONS} value={range} onChange={setRange} />
          <BarChart bars={bars} range={range} />
          {firstRun ? <EmptyState variant="line" headline={c.firstRun} /> : <CostTable rows={view.rows} />}
        </div>
      </SurfaceCard>
      <SurfaceCard>
        <CapEditor capUsd={view.capUsd} focusRequest={anchor === "costs-cap" ? goRequest : 0} onSaved={() => load(range)} />
      </SurfaceCard>
      <div>
        <PillButton variant="quiet" className="h-8 px-0" onClick={() => void command(openLink("openrouter_credits"))}>
          {c.openOpenRouter}
        </PillButton>
      </div>
    </div>
  );
}
