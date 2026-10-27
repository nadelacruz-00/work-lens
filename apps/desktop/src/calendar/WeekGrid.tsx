import { copy } from "../copy";
import { fill, formatDuration, parseDay } from "../format";
import type { DaySummaryView } from "../ipc/types";

const WEEKDAY = new Intl.DateTimeFormat("en-GB", { weekday: "short" });
const WEEKDAY_LONG = new Intl.DateTimeFormat("en-GB", { weekday: "long" });
const DAY_MONTH = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short" });
/** A day's work block is drawn against this many minutes (12 h); longer days fill the column. */
const BLOCK_SCALE_MIN = 720;
const BLOCK_HEIGHT = 120;

/** The weekday name of `YYYY-MM-DD`, long form. */
export const weekdayName = (day: string) => WEEKDAY_LONG.format(parseDay(day));

/**
 * Seven day columns, Monday first: the date, the day's tracked time in mono, one work block sized by
 * the minutes and the day's away stretches as hairline-striped blocks labelled with their length.
 */
export function WeekGrid({ days, today }: { days: DaySummaryView[]; today: string }) {
  const c = copy.calendar;
  return (
    <ol data-grid className="grid min-w-0 grid-cols-7 gap-2">
      {days.map((d) => {
        const date = parseDay(d.day);
        const isToday = d.day === today;
        const tracked = formatDuration(d.workMinutes * 60_000);
        return (
          <li
            key={d.day}
            data-day-column
            data-day={d.day}
            {...(isToday ? { "data-today": "" } : {})}
            aria-label={fill(c.dayColumn, { weekday: WEEKDAY_LONG.format(date), date: DAY_MONTH.format(date), tracked })}
            className={`flex min-w-0 flex-col gap-2 rounded-surface border p-2 ${
              isToday ? "border-accent-ink bg-surface" : "border-hairline bg-surface"
            }`}
          >
            <div className="flex flex-col">
              <span className="text-xs font-semibold text-muted">{WEEKDAY.format(date)}</span>
              <span className="font-mono text-[13px] text-text">{DAY_MONTH.format(date)}</span>
            </div>
            <div className="flex items-end" style={{ height: BLOCK_HEIGHT }}>
              {d.workMinutes > 0 ? (
                <div
                  data-work
                  className="w-full rounded-[3px] bg-accent"
                  style={{ height: `${Math.min(100, Math.max(4, (d.workMinutes / BLOCK_SCALE_MIN) * 100))}%` }}
                />
              ) : null}
            </div>
            <span className="font-mono text-[13px] text-text">{d.workMinutes > 0 ? tracked : "–"}</span>
            {d.away.map((a) => (
              <div
                key={a.startMs}
                data-away
                className="wl-stripes rounded-[3px] border border-hairline px-1 py-1 font-mono text-xs text-muted"
              >
                {fill(c.away, { n: Math.round((a.endMs - a.startMs) / 60_000) })}
              </div>
            ))}
          </li>
        );
      })}
    </ol>
  );
}
