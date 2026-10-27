import type { CostsView } from "../ipc/types";

export const costsView = (over: Partial<CostsView> = {}): CostsView => ({
  monthUsd: 12.4,
  capUsd: 15,
  monthTokens: 128_000,
  monthCalls: 42,
  unknownCostCalls: 0,
  bars: [
    { label: "1", usd: 3.1 },
    { label: "2", usd: 0 },
    { label: "3", usd: 9.3 },
  ],
  rows: [
    {
      kind: "summary",
      id: 5,
      startedAtMs: new Date(2025, 9, 24, 17, 5).getTime(),
      endedAtMs: null,
      calls: 2,
      usd: 1.5,
      unknownCostCalls: 0,
    },
    {
      kind: "recording",
      id: 3,
      startedAtMs: new Date(2025, 9, 24, 9, 0).getTime(),
      endedAtMs: new Date(2025, 9, 24, 12, 30).getTime(),
      calls: 7,
      usd: 0,
      unknownCostCalls: 7,
    },
  ],
  ...over,
});
