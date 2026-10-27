import { describe, expect, it } from "vitest";
import { dayMonthTime, formatDuration, hhmm } from "./format";

const S = 1000;
const M = 60 * S;
const H = 60 * M;

describe("format", () => {
  it("formatDuration matches core vectors", () => {
    expect(formatDuration(0)).toBe("0s");
    expect(formatDuration(30 * S)).toBe("30s");
    expect(formatDuration(5 * M)).toBe("5m");
    expect(formatDuration(1 * H)).toBe("1h");
    expect(formatDuration(2 * H + 34 * M)).toBe("2h 34m");
    // Truncates, and clamps below zero, as core does.
    expect(formatDuration(59_999)).toBe("59s");
    expect(formatDuration(H + 59 * M + 59_999)).toBe("1h 59m");
    expect(formatDuration(-5 * S)).toBe("0s");
  });

  it("hhmm is local 24-hour", () => {
    expect(hhmm(new Date(2025, 9, 24, 9, 5).getTime())).toBe("09:05");
    expect(hhmm(new Date(2025, 9, 24, 23, 59).getTime())).toBe("23:59");
    expect(hhmm(new Date(2025, 9, 24, 0, 0).getTime())).toBe("00:00");
  });

  it("dayMonthTime is local day, short month and 24-hour time", () => {
    expect(dayMonthTime(new Date(2025, 9, 24, 10, 42).getTime())).toBe("24 Oct 10:42");
    expect(dayMonthTime(new Date(2025, 0, 3, 0, 5).getTime())).toBe("03 Jan 00:05");
  });
});
