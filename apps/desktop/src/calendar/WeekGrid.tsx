import { copy } from "../copy";
import { fill, formatDuration, parseDay } from "../format";
import type { DaySummaryView } from "../ipc/types";

const WEEKDAY = new Intl.DateTimeFormat("en-GB", { weekday: "short" });
const WEEKDAY_LONG = new Intl.DateTimeFormat("en-GB", { weekday: "long" });
const DAY_MONTH = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short" });
/** The shared vertical timeline: 12 px an hour, midnight at the top. */
const TIMELINE_HEIGHT = 288;
const GUIDES = [6, 12, 18];

/** Away blocks shorter than this many pixels carry their label only in `title` and for screen readers. */
const MIN_LABEL_PX = 16;

/** Where `[startMs, endMs)` sits on the day's timeline (its backend bounds), in percent of its height. */
function place(day: DaySummaryView, startMs: number, endMs: number): { top: string; height: string } {
  const span = Math.max(1, day.endMs - day.startMs);
  const top = Math.min(100, Math.max(0, ((startMs - day.startMs) / span) * 100));
  const bottom = Math.min(100, Math.max(0, ((endMs - day.startMs) / span) * 100));
  return { top: `${top}%`, height: `${Math.max(0, bottom - top)}%` };
}

/** The weekday name of `YYYY-MM-DD`, long form. */
export const weekdayName = (day: string) => WEEKDAY_LONG.format(parseDay(day));

/**
 * Seven day columns, Monday first, on one shared vertical timeline (midnight at the top): the date,
 * work blocks and hairline-striped away blocks placed by time, and the day's tracked time in mono.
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
            <div data-timeline className="relative" style={{ height: TIMELINE_HEIGHT }}>
              {GUIDES.map((h) => (
                <div
                  key={h}
                  aria-hidden="true"
                  className="absolute inset-x-0 border-t border-hairline"
                  style={{ top: `${(h / 24) * 100}%` }}
                />
              ))}
              {d.work.map((w) => (
                <div
                  key={`w${w.startMs}`}
                  data-work
                  aria-hidden="true"
                  className="absolute inset-x-0 min-h-px rounded-[3px] bg-accent"
                  style={place(d, w.startMs, w.endMs)}
                />
              ))}
              {d.away.map((a) => {
                const label = fill(c.away, { n: Math.round((a.endMs - a.startMs) / 60_000) });
                const placed = place(d, a.startMs, a.endMs);
                const fits = (parseFloat(placed.height) / 100) * TIMELINE_HEIGHT >= MIN_LABEL_PX;
                return (
                  <div
                    key={`a${a.startMs}`}
                    data-away
                    title={label}
                    className="wl-stripes absolute inset-x-0 min-h-px overflow-hidden rounded-[3px] border border-hairline"
                    style={placed}
                  >
                    <span
                      className={
                        fits
                          ? "absolute left-1 top-0 whitespace-nowrap font-mono text-xs text-muted"
                          : "sr-only"
                      }
                    >
                      {label}
                    </span>
                  </div>
                );
              })}
            </div>
            <span className="font-mono text-[13px] text-text">{d.workMinutes > 0 ? tracked : "\u2013"}</span>
          </li>
        );
      })}
    </ol>
  );
}
