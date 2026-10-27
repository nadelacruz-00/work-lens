import { act, fireEvent, render, screen, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FailedBatchView, FeedPageView, FeedRowView } from "../ipc/types";
import { NavProvider, useNav } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { Feed } from "./Feed";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const MIN = 60_000;
const BASE = new Date(2025, 9, 24, 17, 0).getTime();

function session(phase: string) {
  return {
    rev: 1,
    phase,
    sessionId: null,
    startedAtMs: null,
    pausedUntilMs: null,
    away: null,
    capturePaused: [],
    degraded: false,
    linking: false,
  };
}

function visible(i: number): FeedRowView {
  return {
    kind: "visible",
    eventId: i,
    startedAtMs: BASE - i * MIN,
    endedAtMs: BASE - i * MIN + 30_000,
    app: "Nautilus",
    title: `Window ${i}`,
    reason: null,
    count: 1,
  };
}

const ROWS_400 = Array.from({ length: 400 }, (_, i) => visible(i));

function paged(all: FeedRowView[]) {
  return (args?: { beforeMs: number | null; beforeId?: number | null }): FeedPageView => {
    const older = args?.beforeMs == null ? all : all.filter((r) => r.startedAtMs < (args.beforeMs as number));
    const rows = older.slice(0, 200);
    const last = rows.at(-1);
    const hasEarlier = older.length > 200;
    return {
      rows,
      hasEarlier,
      cursor: hasEarlier && last ? { beforeMs: last.startedAtMs, beforeId: last.eventId } : null,
    };
  };
}

function Probe() {
  const nav = useNav();
  return <output data-testid="nav">{`${nav.view}|${nav.anchor ?? ""}`}</output>;
}

function wrap(children: ReactNode) {
  return (
    <NavProvider>
      <NoticeHost>
        {children}
        <Probe />
      </NoticeHost>
    </NavProvider>
  );
}

function serve(rows: FeedRowView[] | ((a?: { beforeMs: number | null; beforeId?: number | null }) => FeedPageView), phase = "recording") {
  bridge.handle("get_status", () => session(phase));
  bridge.handle("get_feed", typeof rows === "function" ? rows : paged(rows));
  bridge.handle("get_failed_batches", () => []);
}

async function mount(node: ReactNode = <Feed />) {
  const view = render(wrap(node));
  await flush();
  return view;
}

beforeEach(() => {
  bridge = installBridgeMock();
  window.matchMedia = ((query: string) => ({
    matches: false,
    media: query,
    addEventListener: () => {},
    removeEventListener: () => {},
  })) as unknown as typeof window.matchMedia;
});
afterEach(() => bridge.reset());

describe("Feed", () => {
  it("400-row fixture renders 200 rows and Show earlier", async () => {
    serve(ROWS_400);
    await mount();
    const list = screen.getByRole("list");
    expect(within(list).getAllByRole("listitem")).toHaveLength(200);
    expect(within(list).getByText("Window 0")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Show newer" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Show earlier" }));
    await flush();
    const last = ROWS_400[199] as FeedRowView;
    expect(bridge.calls.filter((c) => c.cmd === "get_feed").at(-1)).toEqual({
      cmd: "get_feed",
      args: { beforeMs: last.startedAtMs, beforeId: last.eventId },
    });
    const next = within(screen.getByRole("list")).getAllByRole("listitem");
    expect(next).toHaveLength(200);
    expect(within(screen.getByRole("list")).getByText("Window 200")).toBeInTheDocument();
    expect(within(screen.getByRole("list")).queryByText("Window 0")).toBeNull();
    expect(screen.queryByRole("button", { name: "Show earlier" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Show newer" }));
    await flush();
    expect(within(screen.getByRole("list")).getByText("Window 0")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Show earlier" })).toBeInTheDocument();
  });

  it("folded row is announced as N hidden windows, app", async () => {
    const folded: FeedRowView = {
      kind: "hidden",
      eventId: 1,
      startedAtMs: BASE,
      endedAtMs: BASE + 12 * MIN,
      app: null,
      title: null,
      reason: "hidden_app",
      count: 3,
    };
    serve([folded, { ...folded, eventId: 2, count: 1, startedAtMs: BASE - 30 * MIN, endedAtMs: BASE - 25 * MIN, app: "Terminal" }]);
    await mount();
    const row = screen.getByLabelText("3 hidden windows, Hidden app");
    expect(row).toHaveTextContent("Hidden app · 3 windows · 12m");
    // An unfolded hidden row reads app, duration and reason.
    const single = screen.getByText("Terminal · 5m");
    expect(single).toBeInTheDocument();
  });

  it("reason chips navigate to their Privacy anchor", async () => {
    const reasons = ["no_work_signal", "not_approved", "helper_offline", "hidden_app", "self"] as const;
    serve(
      reasons.map((reason, i) => ({
        kind: "hidden" as const,
        eventId: i,
        startedAtMs: BASE - i * 10 * MIN,
        endedAtMs: BASE - i * 10 * MIN + MIN,
        app: null,
        title: null,
        reason,
        count: 1,
      })),
    );
    await mount();
    const expected: [string, string][] = [
      ["No work-profile signal", "privacy-profiles"],
      ["Not approved", "privacy-profiles"],
      ["Helper offline", "privacy-profiles"],
      ["Hidden app", "privacy-hidden-apps"],
      ["WorkLens", "privacy-hidden-apps"],
    ];
    for (const [label, anchor] of expected) {
      fireEvent.click(screen.getByRole("button", { name: new RegExp(`^${label}`) }));
      expect(screen.getByTestId("nav")).toHaveTextContent(`privacy|${anchor}`);
      // Back to Live for the next chip (the feed stays mounted in this harness).
    }
    // The no-work-signal chip says why: its description is one sr-only node the chip points at, not loose text.
    const chip = screen.getByRole("button", { name: /^No work-profile signal/ });
    const desc = screen.getAllByText(/^Personal and unnamed profiles/);
    expect(desc).toHaveLength(1);
    expect(desc[0]!.id).toBe(chip.getAttribute("aria-describedby"));
    expect(desc[0]!.className).toContain("sr-only");
    expect(chip).toHaveAccessibleDescription(
      "Personal and unnamed profiles never send anything; a work profile needs the helper connected",
    );
  });

  it("a hidden row never renders a title even if the DTO had one", async () => {
    serve([
      {
        kind: "hidden",
        eventId: 1,
        startedAtMs: BASE,
        endedAtMs: BASE + MIN,
        app: null,
        title: "Secret window title",
        reason: "hidden_app",
        count: 1,
      },
      {
        kind: "away",
        eventId: 2,
        startedAtMs: BASE - 10 * MIN,
        endedAtMs: BASE - 5 * MIN,
        app: null,
        title: "Away secret",
        reason: null,
        count: 1,
      },
    ]);
    const { container } = await mount();
    expect(container.textContent).not.toContain("Secret window title");
    expect(container.textContent).not.toContain("Away secret");
    expect(screen.getByText("Away · 5m")).toBeInTheDocument();
  });

  it("renders captured, visible and manual rows", async () => {
    serve([
      { ...visible(0), kind: "captured", title: "main.rs" },
      { ...visible(1), title: "Docs" },
      { kind: "manual", eventId: 9, startedAtMs: BASE - 3 * 60 * MIN, endedAtMs: BASE - 150 * MIN, app: null, title: "Review Project B", reason: null, count: 1 },
    ]);
    await mount();
    const items = screen.getAllByRole("listitem");
    expect(items[0]).toHaveTextContent("17:00");
    expect(items[0]).toHaveTextContent("main.rs");
    expect(within(items[0] as HTMLElement).getByText("Captured")).toBeInTheDocument();
    expect(items[0]).toHaveTextContent("N");
    expect(within(items[1] as HTMLElement).queryByText("Captured")).toBeNull();
    expect(items[2]).toHaveTextContent("Offline task · Review Project B · 30m");
  });

  it("long hostile titles render as inert single-line text", async () => {
    const hostile = `<script>alert(1)</script>${"A".repeat(1024)}\u{1F680}שלום`;
    serve([{ ...visible(0), title: hostile }]);
    const { container } = await mount();
    expect(container.querySelector("script")).toBeNull();
    const title = screen.getByText((text) => text.startsWith("<script>alert(1)</script>"));
    expect(title.className).toContain("truncate");
    expect(title.textContent).toBe(hostile);
    expect(title.children).toHaveLength(0);
  });

  it("shows an empty line when there is nothing yet", async () => {
    serve([]);
    await mount();
    expect(screen.getByText("Nothing recorded yet today")).toBeInTheDocument();
  });

  it("reviewing mode shows a timeline strip that expands the full feed", async () => {
    serve([{ ...visible(0), kind: "captured" }, visible(1)], "idle");
    await mount(<Feed reviewing />);
    expect(screen.queryByRole("list")).toBeNull();
    // One stable name; the state is aria-expanded, so it is announced once.
    const toggle = screen.getByRole("button", { name: "Day timeline" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);
    expect(screen.getByRole("button", { name: "Day timeline" })).toHaveAttribute("aria-expanded", "true");
    const list = screen.getByRole("list");
    expect(toggle.getAttribute("aria-controls")).toBe(list.id);
    expect(list.id).not.toBe("");
    expect(screen.getAllByRole("listitem")).toHaveLength(2);
  });

  it("the timeline strip has a text summary of the day", async () => {
    serve(
      [
        { ...visible(0), kind: "captured", endedAtMs: BASE + 30 * MIN - 0 },
        { ...visible(1), endedAtMs: BASE - MIN + 5 * MIN },
        { kind: "away", eventId: 5, startedAtMs: BASE - 20 * MIN, endedAtMs: BASE - 10 * MIN, app: null, title: null, reason: null, count: 1 },
      ],
      "idle",
    );
    await mount(<Feed reviewing />);
    const summary = screen.getByText(/^Captured 30m/);
    expect(summary.className).toContain("sr-only");
    expect(summary).toHaveTextContent("away 10m");
  });

  it("refreshes every 5 s while recording and on summary", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      serve([visible(0)]);
      await mount();
      const feeds = () => bridge.calls.filter((c) => c.cmd === "get_feed").length;
      expect(feeds()).toBe(1);
      await act(async () => {
        vi.advanceTimersByTime(5000);
      });
      expect(feeds()).toBe(2);
      await act(async () => {
        bridge.emit("summary", { source: "stop", outcome: "drafted", draftId: 1, error: null });
      });
      expect(feeds()).toBe(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not poll while idle", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      serve([visible(0)], "idle");
      await mount();
      await act(async () => {
        vi.advanceTimersByTime(20_000);
      });
      expect(bridge.calls.filter((c) => c.cmd === "get_feed")).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("puts a failed-batch notice above the rows", async () => {
    serve([visible(0)]);
    const batches: FailedBatchView[] = [{ batchId: 4, ordinal: 2, frames: 3 }];
    bridge.handle("get_failed_batches", () => batches);
    await mount();
    const notice = screen.getByText("Batch 2 couldn't be summarised");
    const list = screen.getByRole("list");
    expect(notice.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});
