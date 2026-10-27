import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { daySummary } from "../test/calendar-fixture";
import { CapacityRing } from "./CapacityRing";
import { MonthGrid } from "./MonthGrid";
import { ProjectBreakdown } from "./ProjectBreakdown";
import { WeekGrid } from "./WeekGrid";

describe("calendar parts", () => {
  it("ring has an accessible name", () => {
    render(<CapacityRing minutes={1950} capacityHours={40} />);
    const ring = screen.getByRole("img", { name: "32.5 h of 40 h tracked this week" });
    expect(ring).toHaveTextContent("32.5 h");
    expect(ring).toHaveTextContent("of 40 h");
    expect(ring.querySelector("[data-fill]")).not.toBeNull();
  });

  it("ring caps its arc at full when over capacity", () => {
    const { container } = render(<CapacityRing minutes={3000} capacityHours={40} />);
    const arc = container.querySelector("[data-fill]");
    expect(arc?.getAttribute("stroke-dashoffset")).toBe("0");
  });

  it("away block label", () => {
    const start = new Date(2025, 9, 22, 12, 0).getTime();
    const day = daySummary("2025-10-22", 300, { away: [{ startMs: start, endMs: start + 25 * 60_000 }] });
    render(<WeekGrid days={[day]} today="2025-10-22" />);
    const block = screen.getByText("away 25 min");
    expect(block.closest("[data-away]")?.className).toContain("wl-stripes");
  });

  it("work and away blocks are positioned by time on one day timeline", () => {
    const at = (h: number, m = 0) => new Date(2025, 9, 22, h, m).getTime();
    const day = daySummary("2025-10-22", 120, {
      work: [{ startMs: at(9), endMs: at(11) }],
      away: [{ startMs: at(12), endMs: at(12, 25) }],
    });
    const { container } = render(<WeekGrid days={[day]} today="2025-10-22" />);
    const lines = container.querySelectorAll("[data-timeline]");
    expect(lines).toHaveLength(1);
    const work = lines[0]?.querySelector<HTMLElement>("[data-work]");
    const away = lines[0]?.querySelector<HTMLElement>("[data-away]");
    expect(parseFloat(work?.style.top ?? "")).toBeCloseTo(37.5, 1);
    expect(parseFloat(work?.style.height ?? "")).toBeCloseTo(8.33, 1);
    expect(parseFloat(away?.style.top ?? "")).toBeCloseTo(50, 1);
    expect(parseFloat(away?.style.height ?? "")).toBeCloseTo(1.74, 1);
  });

  it("positions use the backend's day bounds, not the browser's", () => {
    // A 23-hour day (DST) that starts at an arbitrary instant: noon is not at 50%.
    const start = 1_800_000_000_000;
    const day = daySummary("2025-10-22", 60, {
      startMs: start,
      endMs: start + 23 * 3_600_000,
      work: [{ startMs: start + 11.5 * 3_600_000, endMs: start + 12.5 * 3_600_000 }],
    });
    const { container } = render(<WeekGrid days={[day]} today="2025-10-22" />);
    const work = container.querySelector<HTMLElement>("[data-work]");
    expect(parseFloat(work?.style.top ?? "")).toBeCloseTo(50, 1);
    expect(parseFloat(work?.style.height ?? "")).toBeCloseTo(100 / 23, 1);
  });

  it("short away blocks keep the label for title and screen readers only", () => {
    const at = (h: number, m = 0) => new Date(2025, 9, 22, h, m).getTime();
    const day = daySummary("2025-10-22", 0, {
      away: [
        { startMs: at(9), endMs: at(9, 20) },
        { startMs: at(13), endMs: at(15) },
      ],
    });
    const { container } = render(<WeekGrid days={[day]} today="2025-10-22" />);
    const [short, long] = [...container.querySelectorAll<HTMLElement>("[data-away]")];
    expect(short?.className).toContain("overflow-hidden");
    expect(short?.getAttribute("title")).toBe("away 20 min");
    expect(within(short as HTMLElement).getByText("away 20 min").className).toContain("sr-only");
    expect(within(long as HTMLElement).getByText("away 120 min").className).not.toContain("sr-only");
  });

  it("breakdown bars are proportional", () => {
    const { container } = render(
      <ProjectBreakdown
        projects={[
          { projectId: 1, name: "Client A", minutes: 400 },
          { projectId: 2, name: "Project B", minutes: 100 },
        ]}
      />,
    );
    const bars = [...container.querySelectorAll<HTMLElement>("[data-bar]")];
    expect(bars.map((b) => b.style.width)).toEqual(["100%", "25%"]);
    expect(screen.getByText("Client A")).toBeInTheDocument();
    expect(screen.getByText("6h 40m")).toBeInTheDocument();
  });

  it("month grid starts on Monday", () => {
    // 2025-10-01 is a Wednesday: two blank cells lead.
    const days = Array.from({ length: 31 }, (_, i) => daySummary(`2025-10-${String(i + 1).padStart(2, "0")}`));
    const { container } = render(<MonthGrid days={days} today="2025-10-24" />);
    expect(container.querySelectorAll("[data-blank]")).toHaveLength(2);
    expect(container.querySelectorAll("[data-day-cell]")).toHaveLength(31);
  });
});
