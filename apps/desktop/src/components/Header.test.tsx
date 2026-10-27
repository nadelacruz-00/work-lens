import { act, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import { NavProvider } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { CostPill } from "./CostPill";
import { Header } from "./Header";
import { StatusPill } from "./StatusPill";
import { WindowEdges } from "./WindowEdges";

vi.mock("../ipc/bridge");
const windowMock = vi.hoisted(() => ({
  close: vi.fn(),
  hide: vi.fn(),
  minimize: vi.fn(),
  toggleMaximize: vi.fn(),
  startResizeDragging: vi.fn(),
}));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => windowMock }));

let bridge: BridgeMock;
const flush = () => act(async () => {});
const MIN = 60_000;
// Fri 24 Oct 2025, 10:00 local.
const NOW = new Date(2025, 9, 24, 10, 0).getTime();

function view(phase: string, extra: Record<string, unknown> = {}) {
  return {
    rev: 1,
    phase,
    sessionId: phase === "idle" ? null : 1,
    startedAtMs: phase === "idle" ? null : NOW - 134 * MIN,
    pausedUntilMs: null,
    away: null,
    capturePaused: [],
    degraded: false,
    linking: false,
    ...extra,
  };
}

function wrap(children: ReactNode) {
  return (
    <NavProvider>
      <NoticeHost>{children}</NoticeHost>
    </NavProvider>
  );
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
  vi.setSystemTime(NOW);
  window.matchMedia = ((query: string) => ({
    matches: false,
    media: query,
    addEventListener: () => {},
    removeEventListener: () => {},
  })) as unknown as typeof window.matchMedia;
  for (const fn of Object.values(windowMock)) fn.mockReset();
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  bridge.handle("get_status", () => view("recording"));
  bridge.handle("get_header", () => ({ costTodayUsd: 0.42, tokensToday: 128_000, unknownCostCalls: 0, today: "2025-10-24" }));
  bridge.handle("get_pairing_state", () => ({
    version: 1,
    pending: [],
    approved: [],
    ignored: [],
    connectedBrowsers: [],
    wrongBrowser: [],
  }));
});
afterEach(() => {
  vi.useRealTimers();
  bridge.reset();
});

/** True when `el` is a control the drag script leaves alone. */
const interactive = (el: Element) => el.tagName === "BUTTON" || el.tagName === "A" || el.tagName === "INPUT";

function Nothing() {
  return null;
}

describe("Header", () => {
  it("every direct header child carries the drag attribute or is interactive with pointer-events none on text", async () => {
    render(wrap(<Header evidenceSlot={<span>evidence</span>} />));
    await flush();
    const root = screen.getByTestId("header");
    expect(root).toHaveAttribute("data-tauri-drag-region");
    expect(root.children.length).toBeGreaterThan(0);
    for (const child of root.children) {
      expect(child.hasAttribute("data-tauri-drag-region") || interactive(child), child.outerHTML).toBe(true);
    }
    // Below: every element is a control, a drag region, or a pointer-events-none subtree
    // (pointer-events is inherited), so a click on text drags the window.
    const offenders: string[] = [];
    const walk = (el: Element) => {
      if (interactive(el)) {
        expect(el.hasAttribute("data-tauri-drag-region"), "buttons never carry the drag attribute").toBe(false);
        return;
      }
      if (el.classList.contains("pointer-events-none")) return;
      if (!el.hasAttribute("data-tauri-drag-region")) offenders.push(el.outerHTML.slice(0, 80));
      for (const c of el.children) walk(c);
    };
    walk(root);
    expect(offenders).toEqual([]);
    expect(screen.getByText("evidence").closest(".pointer-events-none")).not.toBeNull();
    expect(screen.queryByRole("button", { name: /maximi/i })).toBeNull();
  });

  it("an evidence slot with nothing to show leaves no row", async () => {
    render(wrap(<Header evidenceSlot={<Nothing />} />));
    await flush();
    const slot = screen.getByTestId("header").querySelector(".font-mono") as HTMLElement;
    // `empty:hidden` collapses the wrapper while nothing is rendered in it.
    expect(slot).toBeEmptyDOMElement();
    expect(slot.className).toContain("empty:hidden");
  });

  it("close glyph calls close() and never hide()", async () => {
    render(wrap(<Header />));
    await flush();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await flush();
    expect(windowMock.close).toHaveBeenCalledTimes(1);
    expect(windowMock.hide).not.toHaveBeenCalled();
  });

  it("minimise calls minimize()", async () => {
    render(wrap(<Header />));
    await flush();
    fireEvent.click(screen.getByRole("button", { name: "Minimise" }));
    await flush();
    expect(windowMock.minimize).toHaveBeenCalledTimes(1);
    expect(windowMock.close).not.toHaveBeenCalled();
  });

  it("shows the date as en-GB weekday, day and month", async () => {
    render(wrap(<Header />));
    await flush();
    expect(screen.getByText("Fri 24 Oct")).toBeInTheDocument();
  });

  it("the gear opens Settings", async () => {
    render(<App />);
    await flush();
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    await flush();
    expect(screen.getByRole("dialog", { name: "Settings" })).toBeInTheDocument();
  });
});

describe("StatusPill", () => {
  it.each([
    [view("recording"), "Recording · 2h 14m"],
    [view("recording", { startedAtMs: NOW - 5 * MIN - 59_000 }), "Recording · 0h 5m"],
    [view("paused"), "Paused"],
    [view("paused", { pausedUntilMs: new Date(2025, 9, 24, 11, 30).getTime() }), "Paused until 11:30"],
    [view("idle"), "Idle"],
    [view("summarizing"), "Summarising"],
    [view("idle", { linking: true }), "Connecting extension…"],
    [view("recording", { degraded: true }), "Degraded"],
  ])("status pill copy per phase and linking: %o shows %s", async (v, text) => {
    bridge.handle("get_status", () => v);
    render(wrap(<StatusPill />));
    await flush();
    expect(screen.getByTestId("status-pill")).toHaveTextContent(text);
  });

  it("the recording time follows the clock", async () => {
    render(wrap(<StatusPill />));
    await flush();
    expect(screen.getByTestId("status-pill")).toHaveTextContent("Recording · 2h 14m");
    await act(async () => {
      vi.advanceTimersByTime(MIN);
    });
    expect(screen.getByTestId("status-pill")).toHaveTextContent("Recording · 2h 15m");
  });
});

describe("CostPill", () => {
  it("cost pill formats $0.42 · 128k tokens", async () => {
    render(wrap(<CostPill />));
    await flush();
    expect(screen.getByTestId("cost-pill")).toHaveTextContent("$0.42 · 128k tokens");
  });

  it("shows small token counts as they are and refreshes on summary and every 60 s", async () => {
    let tokens = 950;
    bridge.handle("get_header", () => ({ costTodayUsd: 0.004, tokensToday: tokens, unknownCostCalls: 0, today: "2025-10-24" }));
    render(wrap(<CostPill />));
    await flush();
    expect(screen.getByTestId("cost-pill")).toHaveTextContent("$0.00 · 950 tokens");
    tokens = 1_499;
    bridge.emit("summary", { source: "stop", outcome: "drafted", draftId: 1, error: null });
    await flush();
    expect(screen.getByTestId("cost-pill")).toHaveTextContent("$0.00 · 1k tokens");
    tokens = 2_500;
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    await flush();
    expect(screen.getByTestId("cost-pill")).toHaveTextContent("$0.00 · 3k tokens");
  });
});

describe("close-requested", () => {
  it("close-requested opens the modal and confirm calls quit_app", async () => {
    bridge.handle("quit_app", () => undefined);
    render(<App />);
    await flush();
    bridge.emit("close-requested", null);
    await flush();
    const dialog = screen.getByRole("dialog", { name: "Stop session and quit?" });
    expect(dialog).toHaveTextContent(
      "Recording stops now. Frames not yet summarised stay encrypted until you open WorkLens again.",
    );
    fireEvent.click(screen.getByRole("button", { name: "Keep recording" }));
    await flush();
    expect(bridge.calls.some((c) => c.cmd === "quit_app")).toBe(false);

    bridge.emit("close-requested", null);
    await flush();
    fireEvent.click(screen.getByRole("button", { name: "Stop and quit" }));
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "quit_app")).toHaveLength(1);
  });

  it("while summarising the modal says quitting cancels the summary", async () => {
    bridge.handle("quit_app", () => undefined);
    render(<App />);
    await flush();
    bridge.emit("close-requested", "summarizing");
    await flush();
    const dialog = screen.getByRole("dialog", { name: "Stop session and quit?" });
    expect(dialog).toHaveTextContent("Quitting cancels the summary in progress. Your recorded events are kept.");
    expect(dialog).not.toHaveTextContent("Recording stops now");
    fireEvent.click(screen.getByRole("button", { name: "Keep summarising" }));
    await flush();
    expect(bridge.calls.some((c) => c.cmd === "quit_app")).toBe(false);
    // Recording or paused: the recording copy.
    bridge.emit("close-requested", "paused");
    await flush();
    expect(screen.getByRole("dialog", { name: "Stop session and quit?" })).toHaveTextContent("Recording stops now.");
  });

  it("a second close-requested while the modal is open does not stack another", async () => {
    render(<App />);
    await flush();
    bridge.emit("close-requested", null);
    bridge.emit("close-requested", null);
    await flush();
    expect(screen.getAllByRole("dialog", { name: "Stop session and quit?" })).toHaveLength(1);
  });
});

describe("WindowEdges", () => {
  it("edges call startResizeDragging with the zone's direction", () => {
    render(<WindowEdges />);
    const directions = ["North", "South", "East", "West", "NorthEast", "NorthWest", "SouthEast", "SouthWest"];
    const zones = document.querySelectorAll("[data-resize]");
    expect([...zones].map((z) => z.getAttribute("data-resize")).sort()).toEqual([...directions].sort());
    for (const zone of zones) {
      fireEvent.mouseDown(zone, { button: 0 });
      expect(windowMock.startResizeDragging).toHaveBeenLastCalledWith(zone.getAttribute("data-resize"));
    }
    expect(windowMock.startResizeDragging).toHaveBeenCalledTimes(8);
    fireEvent.mouseDown(zones[0]!, { button: 2 });
    expect(windowMock.startResizeDragging).toHaveBeenCalledTimes(8);
  });
});
