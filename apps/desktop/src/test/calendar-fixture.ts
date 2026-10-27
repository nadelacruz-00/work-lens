import type { CalendarView, DaySummaryView } from "../ipc/types";

const DAYS = ["2025-10-20", "2025-10-21", "2025-10-22", "2025-10-23", "2025-10-24", "2025-10-25", "2025-10-26"];

const bounds = (day: string) => {
  const [y = 1970, m = 1, d = 1] = day.split("-").map(Number);
  return { startMs: new Date(y, m - 1, d).getTime(), endMs: new Date(y, m - 1, d + 1).getTime() };
};

export const daySummary = (day: string, workMinutes = 0, over: Partial<DaySummaryView> = {}): DaySummaryView => ({
  day,
  ...bounds(day),
  workMinutes,
  hiddenMinutes: 0,
  work: [],
  away: [],
  projects: workMinutes > 0 ? [{ projectId: 1, name: "Client A", minutes: workMinutes }] : [],
  ...over,
});

/** A Monday-first week of 2025-10-20 with 32 h tracked against 40 h. */
export const calendarView = (over: Partial<CalendarView> = {}): CalendarView => ({
  mode: "week",
  today: "2025-10-24",
  days: DAYS.map((d, i) => daySummary(d, i < 4 ? 480 : 0)),
  weekMinutes: 1920,
  capacityHours: 40,
  overwork: null,
  projects: [
    { projectId: 1, name: "Client A", minutes: 1440 },
    { projectId: 2, name: "Project B", minutes: 360 },
    { projectId: null, name: "Unassigned", minutes: 120 },
  ],
  ...over,
});
