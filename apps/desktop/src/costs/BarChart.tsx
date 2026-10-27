import { copy } from "../copy";
import { fill } from "../format";
import type { ChartRange, CostBar } from "../ipc/types";

const W = 720;
const H = 200;
const AXIS = 22;
const TOP = 8;

const usd = (n: number) => `$${n.toFixed(2)}`;

/** One sentence for the series, for the chart's accessible name. */
export function chartLabel(bars: CostBar[], range: ChartRange): string {
  const total = bars.reduce((sum, b) => sum + b.usd, 0);
  const top = bars.reduce<CostBar | null>((best, b) => (!best || b.usd > best.usd ? b : best), null);
  if (!top || top.usd <= 0) return copy.costs.chartNone;
  return fill(copy.costs.chart, {
    unit: copy.costs.unit[range],
    n: bars.length,
    total: usd(total),
    label: top.label,
    top: usd(top.usd),
  });
}

/** Spend per day or month as plain SVG: accent bars on a hairline baseline, mono axis labels. */
export function BarChart({ bars, range }: { bars: CostBar[]; range: ChartRange }) {
  const max = Math.max(...bars.map((b) => b.usd), 0);
  const slot = W / Math.max(bars.length, 1);
  const barW = Math.min(slot * 0.62, 48);
  const plot = H - AXIS - TOP;
  return (
    <svg
      role="img"
      aria-label={chartLabel(bars, range)}
      viewBox={`0 0 ${W} ${H}`}
      className="h-auto w-full max-w-[720px]"
    >
      <line x1={0} x2={W} y1={H - AXIS} y2={H - AXIS} className="stroke-hairline" strokeWidth={1} />
      {bars.map((b, i) => {
        const h = max > 0 ? Math.max((b.usd / max) * plot, b.usd > 0 ? 2 : 0) : 0;
        const x = i * slot + (slot - barW) / 2;
        const showLabel = bars.length <= 12 || i === 0 || ((i + 1) % 5 === 0 && bars.length - i > 2);
        return (
          <g key={`${i}-${b.label}`}>
            <rect
              data-bar
              x={x}
              y={H - AXIS - h}
              width={barW}
              height={h}
              rx={Math.min(3, barW / 2)}
              className="fill-accent"
            />
            {showLabel && b.label ? (
              <text
                x={x + barW / 2}
                y={H - 6}
                textAnchor="middle"
                className="fill-muted font-mono"
                fontSize={11}
              >
                {b.label}
              </text>
            ) : null}
          </g>
        );
      })}
    </svg>
  );
}
