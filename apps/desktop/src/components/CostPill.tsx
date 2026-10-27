import { useEffect, useState } from "react";
import { copy } from "../copy";
import { subscribe } from "../ipc/bridge";
import { getHeader } from "../ipc/commands";
import type { HeaderInfo } from "../ipc/types";

const REFRESH_MS = 60_000;

/** "950" below a thousand, else "128k". */
export function formatTokens(n: number): string {
  return n >= 1000 ? `${Math.round(n / 1000)}k` : String(n);
}

export function costText(h: Pick<HeaderInfo, "costTodayUsd" | "tokensToday">): string {
  return copy.header.cost.replace("{usd}", h.costTodayUsd.toFixed(2)).replace("{tokens}", formatTokens(h.tokensToday));
}

/** Today's spend. Refreshed on every `summary` and every 60 s; a failed read keeps the last value. */
export function CostPill() {
  const [header, setHeader] = useState<HeaderInfo | null>(null);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    const refresh = () => {
      getHeader()
        .then((h) => {
          if (active) setHeader(h);
        })
        .catch(() => undefined);
    };
    subscribe("summary", refresh)
      .then((u) => {
        if (active) unlisten = u;
        else u();
      })
      .catch(() => undefined);
    refresh();
    const t = setInterval(refresh, REFRESH_MS);
    return () => {
      active = false;
      clearInterval(t);
      unlisten?.();
    };
  }, []);
  return (
    <span data-testid="cost-pill" className="pointer-events-none rounded-full border border-hairline bg-surface px-3 py-1 font-mono text-[13px] text-text">
      {header ? costText(header) : " "}
    </span>
  );
}
