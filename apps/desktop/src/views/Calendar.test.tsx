import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NavProvider } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { calendarView, daySummary } from "../test/calendar-fixture";
import { mockWidth } from "../test/session-fixture";
import { Calendar } from "./Calendar";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
let today = "2025-10-24";
const calls = () => bridge.calls.filter((c) => c.cmd === "get_calendar");

beforeEach(() => {
  today = "2025-10-24";
  mockWidth(1400);
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  bridge.handle("get_calendar", () => calendarView());
  bridge.handle("get_day_overview", () => ({ today, hasDraft: false, yesterday: null }));
});
afterEach(() => {
  bridge.reset();
  vi.useRealTimers();
});

async function mount() {
  const out = render(
    <NavProvider>
      <NoticeHost>
        <Calendar />
      </NoticeHost>
    </NavProvider>,
  );
  await flush();
  await flush();
  return out;
}

describe("Calendar", () => {
  it("first-week ring at 0 with copy", async () => {
    bridge.handle("get_calendar", () =>
      calendarView({
        days: ["2025-10-20", "2025-10-21", "2025-10-22", "2025-10-23", "2025-10-24", "2025-10-25", "2025-10-26"].map((d) =>
          daySummary(d),
        ),
        weekMinutes: 0,
        projects: [],
      }),
    );
    await mount();
    expect(screen.getByRole("img", { name: "0 h of 40 h tracked this week" })).toBeInTheDocument();
    expect(screen.getByText("No tracked days yet · this week fills in as you record")).toBeInTheDocument();
    expect(document.querySelector("[data-today]")).toHaveAttribute("data-day", "2025-10-24");
  });

  it("overwork notice above the grid", async () => {
    bridge.handle("get_calendar", () =>
      calendarView({ weekMinutes: 2460, overwork: { kind: "week", minutes: 2460, day: null } }),
    );
    const { container } = await mount();
    const notice = screen.getByText("Over capacity: 41 h tracked this week against 40 h");
    const grid = container.querySelector("[data-grid]");
    expect(grid).not.toBeNull();
    expect(notice.compareDocumentPosition(grid as Node) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("long day notice names the weekday", async () => {
    bridge.handle("get_calendar", () =>
      calendarView({ overwork: { kind: "day", minutes: 660, day: "2025-10-22" } }),
    );
    await mount();
    expect(screen.getByText("Long day: 11 h on Wednesday")).toHaveAttribute("role", "status");
  });

  it("week default and month toggle", async () => {
    await mount();
    expect(screen.getByRole("radio", { name: "Week" })).toHaveAttribute("aria-checked", "true");
    expect(calls()[0]?.args).toMatchObject({ mode: "week" });
    expect(document.querySelectorAll("[data-day-column]")).toHaveLength(7);

    bridge.handle("get_calendar", (a) =>
      a.mode === "month"
        ? calendarView({
            mode: "month",
            days: Array.from({ length: 31 }, (_, i) => daySummary(`2025-10-${String(i + 1).padStart(2, "0")}`, i === 0 ? 150 : 0)),
          })
        : calendarView(),
    );
    fireEvent.click(screen.getByRole("radio", { name: "Month" }));
    await flush();
    expect(calls().at(-1)?.args).toMatchObject({ mode: "month" });
    expect(document.querySelectorAll("[data-day-cell]")).toHaveLength(31);
    expect(within(document.querySelector('[data-day="2025-10-01"]') as HTMLElement).getByText("2h 30m")).toBeInTheDocument();
  });

  it("arrows move the anchor by a week", async () => {
    await mount();
    const first = (calls()[0]?.args as { anchor: string }).anchor;
    expect(first).toBe("2025-10-24");
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    await flush();
    const next = (calls().at(-1)?.args as { anchor: string }).anchor;
    const gap = (new Date(`${next}T12:00:00`).getTime() - new Date(`${first}T12:00:00`).getTime()) / 86_400_000;
    expect(Math.round(gap)).toBe(7);
    fireEvent.click(screen.getByRole("button", { name: "Previous" }));
    await flush();
    expect((calls().at(-1)?.args as { anchor: string }).anchor).toBe(first);
  });

  it("the first anchor is the backend's today, not the browser's", async () => {
    today = "2031-03-09";
    await mount();
    expect(calls()[0]?.args).toMatchObject({ mode: "week", anchor: "2031-03-09" });
  });

  it("reloads on session and summary events", async () => {
    await mount();
    const n = calls().length;
    act(() => bridge.emit("session", {}));
    await flush();
    expect(calls()).toHaveLength(n + 1);
    act(() => bridge.emit("summary", {}));
    await flush();
    expect(calls()).toHaveLength(n + 2);
  });

  it("a view left open across midnight moves to the new day", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    await mount();
    bridge.handle("get_calendar", (a) => calendarView({ today: a.anchor }));
    today = "2025-10-25";
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    await flush();
    expect(calls().at(-1)?.args).toMatchObject({ anchor: "2025-10-25" });
    expect(document.querySelector("[data-today]")).toHaveAttribute("data-day", "2025-10-25");
  });
});
