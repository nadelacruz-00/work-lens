import { useCallback, useEffect, useRef, useState } from "react";
import { CapacityRing } from "../calendar/CapacityRing";
import { MonthGrid } from "../calendar/MonthGrid";
import { ProjectBreakdown } from "../calendar/ProjectBreakdown";
import { WeekGrid, weekdayName } from "../calendar/WeekGrid";
import { PillButton } from "../components/primitives/PillButton";
import { Segmented } from "../components/primitives/Segmented";
import { SurfaceCard } from "../components/primitives/SurfaceCard";
import { copy } from "../copy";
import { dayString, fill, hoursLabel, parseDay } from "../format";
import { getCalendar } from "../ipc/commands";
import type { CalendarView, GridMode } from "../ipc/types";
import { useCommand } from "../notices/NoticeHost";

const c = copy.calendar;
const OPTIONS: { value: GridMode; label: string }[] = [
  { value: "week", label: c.grid.week },
  { value: "month", label: c.grid.month },
];
const DAY_MONTH = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short" });
const MONTH_YEAR = new Intl.DateTimeFormat("en-GB", { month: "long", year: "numeric" });

/** The anchor one step on: a week, or the first of the next or previous month. */
export function step(anchor: string, mode: GridMode, dir: 1 | -1): string {
  const d = parseDay(anchor);
  if (mode === "week") {
    d.setDate(d.getDate() + 7 * dir);
  } else {
    d.setDate(1);
    d.setMonth(d.getMonth() + dir);
  }
  return dayString(d);
}

function rangeTitle(view: CalendarView): string {
  const first = view.days[0];
  const last = view.days.at(-1);
  if (!first || !last) return "";
  if (view.mode === "month") return MONTH_YEAR.format(parseDay(first.day));
  return `${DAY_MONTH.format(parseDay(first.day))} – ${DAY_MONTH.format(parseDay(last.day))}`;
}

/** Workload & Calendar: this week against capacity, the week or month grid, the notice and the project bars. */
export function Calendar() {
  const command = useCommand();
  const [mode, setMode] = useState<GridMode>("week");
  const [anchor, setAnchor] = useState(() => dayString(new Date()));
  const [view, setView] = useState<CalendarView | null>(null);
  const [failed, setFailed] = useState(false);
  const latest = useRef(0);

  const load = useCallback(() => {
    const ticket = ++latest.current;
    void getCalendar(mode, anchor)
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
  }, [mode, anchor, command]);
  useEffect(load, [load]);

  if (!view) {
    return (
      <div className="flex min-w-0 max-w-[960px] flex-col gap-6">
        <h1 className="sr-only">{copy.shell.views.calendar}</h1>
        {failed ? (
          <div className="flex flex-wrap items-center gap-3 text-sm text-text">
            <span>{c.loadFailed}</span>
            <PillButton variant="quiet" className="h-8 px-3" onClick={load}>
              {c.retry}
            </PillButton>
          </div>
        ) : null}
      </div>
    );
  }

  const untracked = view.weekMinutes === 0 && view.days.every((d) => d.workMinutes === 0);
  const notice = view.overwork
    ? view.overwork.kind === "week"
      ? fill(c.overwork.week, { h: hoursLabel(view.overwork.minutes), capacity: view.capacityHours })
      : fill(c.overwork.day, {
          h: hoursLabel(view.overwork.minutes),
          weekday: view.overwork.day ? weekdayName(view.overwork.day) : "",
        })
    : null;

  return (
    <div className="flex min-w-0 max-w-[960px] flex-col gap-6">
      <h1 className="sr-only">{copy.shell.views.calendar}</h1>
      <div className="flex flex-wrap items-center gap-6">
        <CapacityRing minutes={view.weekMinutes} capacityHours={view.capacityHours} />
        {untracked ? <p className="text-sm text-muted">{c.firstWeek}</p> : null}
      </div>
      <SurfaceCard>
        <div className="flex min-w-0 flex-col gap-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <Segmented label={c.grid.label} options={OPTIONS} value={mode} onChange={setMode} />
            <div className="flex items-center gap-2">
              <PillButton
                variant="secondary"
                className="size-8 px-0"
                aria-label={c.previous}
                onClick={() => setAnchor((a) => step(a, mode, -1))}
              >
                <span aria-hidden="true">{"‹"}</span>
              </PillButton>
              <span className="min-w-32 text-center font-mono text-[13px] text-text">{rangeTitle(view)}</span>
              <PillButton
                variant="secondary"
                className="size-8 px-0"
                aria-label={c.next}
                onClick={() => setAnchor((a) => step(a, mode, 1))}
              >
                <span aria-hidden="true">{"›"}</span>
              </PillButton>
            </div>
          </div>
          {notice ? (
            <p role="status" className="rounded-surface bg-marigold-surface px-4 py-3 text-sm text-text">
              {notice}
            </p>
          ) : null}
          {view.mode === "month" ? (
            <MonthGrid days={view.days} today={view.today} />
          ) : (
            <WeekGrid days={view.days} today={view.today} />
          )}
        </div>
      </SurfaceCard>
      <SurfaceCard title={c.projects}>
        <ProjectBreakdown projects={view.projects} />
      </SurfaceCard>
    </div>
  );
}
