import { render } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { FeedRowView } from "../ipc/types";
import { FeedRow } from "./FeedRow";

const format = vi.hoisted(() => ({ calls: 0 }));
vi.mock("../format", async (original) => {
  const actual = await original<typeof import("../format")>();
  return {
    ...actual,
    formatDuration: (ms: number) => {
      format.calls += 1;
      return actual.formatDuration(ms);
    },
  };
});

const closed: FeedRowView = {
  kind: "visible",
  eventId: 1,
  startedAtMs: 1_000_000,
  endedAtMs: 1_060_000,
  app: "Nautilus",
  title: "Home",
  reason: null,
  count: 1,
};
const open: FeedRowView = { ...closed, eventId: 2, endedAtMs: null };

beforeEach(() => {
  format.calls = 0;
});

describe("FeedRow", () => {
  it("a closed row does not render again on the 5 s tick or a refetch of the same data", () => {
    const { rerender } = render(
      <ul>
        <FeedRow row={closed} now={2_000_000} />
      </ul>,
    );
    const first = format.calls;
    expect(first).toBeGreaterThan(0);
    // The next tick: a later `now` and a fresh object with the same fields.
    rerender(
      <ul>
        <FeedRow row={{ ...closed }} now={2_005_000} />
      </ul>,
    );
    expect(format.calls).toBe(first);
  });

  it("an open row follows the clock", () => {
    const { rerender, container } = render(
      <ul>
        <FeedRow row={open} now={1_060_000} />
      </ul>,
    );
    const first = format.calls;
    rerender(
      <ul>
        <FeedRow row={{ ...open }} now={1_120_000} />
      </ul>,
    );
    expect(format.calls).toBeGreaterThan(first);
    expect(container.textContent).toContain("Home");
  });
});
