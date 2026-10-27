import { formatDuration, parseDay } from "../format";
import type { DaySummaryView } from "../ipc/types";

const HEADS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/** The month as Monday-first rows of day cells, each with the day's tracked time in mono. */
export function MonthGrid({ days, today }: { days: DaySummaryView[]; today: string }) {
  const first = days[0];
  const lead = first ? (parseDay(first.day).getDay() + 6) % 7 : 0;
  return (
    <div data-grid className="flex min-w-0 flex-col gap-1">
      <div aria-hidden="true" className="grid grid-cols-7 gap-1 text-xs font-semibold text-muted">
        {HEADS.map((h) => (
          <span key={h}>{h}</span>
        ))}
      </div>
      <ol className="grid min-w-0 grid-cols-7 gap-1">
        {Array.from({ length: lead }, (_, i) => (
          <li key={`blank-${i}`} data-blank aria-hidden="true" />
        ))}
        {days.map((d) => {
          const isToday = d.day === today;
          return (
            <li
              key={d.day}
              data-day-cell
              data-day={d.day}
              {...(isToday ? { "data-today": "" } : {})}
              className={`flex min-h-14 min-w-0 flex-col justify-between rounded-[6px] border p-1.5 ${
                isToday ? "border-accent-ink bg-surface" : "border-hairline bg-surface"
              }`}
            >
              <span className="font-mono text-xs text-muted">{Number(d.day.slice(8))}</span>
              <span className="font-mono text-[13px] text-text">
                {d.workMinutes > 0 ? formatDuration(d.workMinutes * 60_000) : " "}
              </span>
            </li>
          );
        })}
      </ol>
    </div>
  );
}
