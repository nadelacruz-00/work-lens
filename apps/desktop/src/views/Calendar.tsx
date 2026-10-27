import { EmptyState } from "../components/EmptyState";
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
import { subscribe } from "../ipc/bridge";
import { getCalendar, getDayOverview } from "../ipc/commands";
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
  // Local "today" comes from the backend's zone; null until it answers.
  const [anchor, setAnchor] = useState<string | null>(null);
  const [view, setView] = useState<CalendarView | null>(null);
  const [failed, setFailed] = useState(false);
  const latest = useRef(0);
  const anchorRef = useRef<string | null>(null);
  const todayRef = useRef<string | null>(null);
  anchorRef.current = anchor;

  const load = useCallback(() => {
    if (anchor === null) return;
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

  // Today from the backend: the first anchor, and again every minute so a view left open
  // across midnight moves on (a view the user navigated away from only reloads).
  const syncToday = useCallback(
    (first: boolean) => {
      getDayOverview()
        .then((o) => {
          const prev = todayRef.current;
          todayRef.current = o.today;
          if (first || anchorRef.current === null) setAnchor((a) => a ?? o.today);
          else if (prev !== null && prev !== o.today) {
            if (anchorRef.current === prev) setAnchor(o.today);
            else load();
          }
        })
        .catch((e) => {
          if (first) {
            setFailed(true);
            void command(Promise.reject(e));
          }
        });
    },
    [command, load],
  );
  const syncRef = useRef(syncToday);
  syncRef.current = syncToday;
  useEffect(() => {
    syncRef.current(true);
    const timer = setInterval(() => syncRef.current(false), 60_000);
    return () => clearInterval(timer);
  }, []);

  // Recording and summaries change the figures.
  const loadRef = useRef(load);
  loadRef.current = load;
  useEffect(() => {
    let active = true;
    const unlisten: (() => void)[] = [];
    for (const event of ["session", "summary"]) {
      subscribe(event, () => loadRef.current())
        .then((u) => {
          if (active) unlisten.push(u);
          else u();
        })
        .catch(() => undefined);
    }
    return () => {
      active = false;
      unlisten.forEach((u) => u());
    };
  }, []);

  if (!view) {
    return (
      <div className="flex min-w-0 max-w-[960px] flex-col gap-6">
        <h1 className="sr-only">{copy.shell.views.calendar}</h1>
        {failed ? (
          <div className="flex flex-wrap items-center gap-3 text-sm text-text">
            <span>{c.loadFailed}</span>
            <PillButton
              variant="quiet"
              className="h-8 px-3"
              onClick={() => (anchor === null ? syncToday(true) : load())}
            >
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
        {untracked ? <EmptyState variant="line" headline={c.firstWeek} /> : null}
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
                onClick={() => setAnchor((a) => (a === null ? a : step(a, mode, -1)))}
              >
                <span aria-hidden="true">{"‹"}</span>
              </PillButton>
              <span className="min-w-32 text-center font-mono text-[13px] text-text">{rangeTitle(view)}</span>
              <PillButton
                variant="secondary"
                className="size-8 px-0"
                aria-label={c.next}
                onClick={() => setAnchor((a) => (a === null ? a : step(a, mode, 1)))}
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
