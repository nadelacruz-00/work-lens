import { copy } from "../copy";
import { dayMonth, fill, hhmm } from "../format";
import type { CostRowView } from "../ipc/types";

const MAX_ROWS = 200;
const c = copy.costs;

function cost(r: CostRowView): string {
  if (r.calls > 0 && r.unknownCostCalls === r.calls) return c.unknownCost;
  if (r.usd > 0 && r.usd < 0.01) return c.underCent;
  return `$${r.usd.toFixed(2)}`;
}

/** Sessions and summaries, newest first (at most 200 rows). Mono columns. */
export function CostTable({ rows }: { rows: CostRowView[] }) {
  if (rows.length === 0) return <p className="text-sm text-muted">{c.none}</p>;
  const shown = rows.slice(0, MAX_ROWS);
  const th = "pb-2 pr-4 text-left text-xs font-semibold text-muted";
  return (
    <div className="min-w-0 overflow-x-auto">
      <table className="w-full min-w-[420px] border-collapse font-mono text-[13px] text-text">
        <thead>
          <tr>
            <th className={th}>{c.columns.date}</th>
            <th className={th}>{c.columns.time}</th>
            <th className={th}>{c.columns.kind}</th>
            <th className={`${th} text-right`}>{c.columns.requests}</th>
            <th className={`${th} pr-0 text-right`}>{c.columns.cost}</th>
          </tr>
        </thead>
        <tbody>
          {shown.map((r) => (
            <tr key={`${r.kind}-${r.id}`} className="border-t border-hairline">
              <td className="py-2 pr-4">{dayMonth(r.startedAtMs)}</td>
              <td className="py-2 pr-4">{hhmm(r.startedAtMs)}</td>
              <td className="py-2 pr-4">{c.kind[r.kind]}</td>
              <td className="py-2 pr-4 text-right">{r.calls}</td>
              <td className="py-2 text-right">{cost(r)}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {rows.length > MAX_ROWS ? (
        <p className="mt-2 text-sm text-muted">{fill(c.capped, { shown: MAX_ROWS, total: rows.length })}</p>
      ) : null}
    </div>
  );
}
