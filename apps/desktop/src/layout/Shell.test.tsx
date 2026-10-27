import { act, fireEvent, render, renderHook, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { useShortcut } from "./shortcuts";

vi.mock("../ipc/bridge");
const windowMock = vi.hoisted(() => ({ close: vi.fn(), hide: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => windowMock }));

let bridge: BridgeMock;
const flush = () => act(async () => {});
const session = (phase: string, rev = 1) => ({ rev, phase });
const profile = (n: number) => ({ id: n });

/** matchMedia that answers `(max-width: N px)` from a fake viewport width. */
function setViewport(width: number) {
  window.matchMedia = ((query: string) => {
    const max = /max-width:\s*(\d+)px/.exec(query);
    return {
      matches: max ? width <= Number(max[1]) : false,
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    };
  }) as unknown as typeof window.matchMedia;
}

async function mount(phase = "idle", pending = 0) {
  bridge.handle("get_status", () => session(phase));
  bridge.handle("get_pairing_state", () => ({
    version: 1,
    pending: Array.from({ length: pending }, (_, i) => profile(i)),
    approved: [],
    ignored: [],
    connectedBrowsers: [],
    wrongBrowser: [],
  }));
  render(<App />);
  await flush();
}
const key = (init: KeyboardEventInit, target: Element = document.body) => {
  fireEvent.keyDown(target, init);
  return flush();
};
const heading = () => screen.getByRole("heading", { level: 1 });

beforeEach(() => {
  setViewport(1440);
  windowMock.close.mockClear();
  windowMock.hide.mockClear();
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  bridge.handle("start_session", () => session("recording", 2));
  bridge.handle("stop_and_summarize", () => session("summarizing", 3));
});
afterEach(() => bridge.reset());

describe("Shell layout", () => {
  it("full at 1440", async () => {
    await mount();
    const nav = screen.getByRole("navigation", { name: "Views" });
    expect(nav).toHaveAttribute("data-mode", "full");
    expect(nav).toHaveClass("w-60");
    expect(within(nav).getAllByRole("button").map((b) => b.textContent?.replace(/\d+$/, ""))).toEqual([
      "Live Workspace",
      "Privacy",
      "Costs",
      "Calendar",
    ]);
    expect(nav).toHaveTextContent(/WorkLens 0\.\d+\.\d+/);
    expect(screen.getByRole("main")).not.toHaveAttribute("data-layout");
  });

  it("rail at 1150", async () => {
    setViewport(1150);
    await mount();
    const nav = screen.getByRole("navigation", { name: "Views" });
    expect(nav).toHaveAttribute("data-mode", "rail");
    expect(nav).toHaveClass("w-14");
    const costs = within(nav).getByRole("button", { name: "Costs" });
    expect(costs).toHaveAttribute("title", "Costs");
    expect(costs).toHaveClass("wl-focus", "size-14");
    expect(costs).toHaveTextContent("");
    expect(screen.getByRole("main")).not.toHaveAttribute("data-layout");
  });

  it("stacked at 1024", async () => {
    setViewport(1024);
    await mount();
    expect(screen.getByRole("navigation", { name: "Views" })).toHaveAttribute("data-mode", "rail");
    expect(screen.getByRole("main")).toHaveAttribute("data-layout", "stacked");
  });

  it("puts the header first, then the status bar, then the body, inside the notice wrapper", async () => {
    await mount();
    expect(screen.getByRole("banner")).toHaveClass("order-1", "h-14");
    expect(screen.getByRole("status")).toHaveClass("order-2");
    expect(screen.getByRole("navigation", { name: "Views" }).parentElement).toHaveClass("order-3", "flex-1");
    expect(screen.getByRole("status").parentElement).toHaveClass("flex", "flex-col", "h-screen");
  });

  it("clicking an item switches the view", async () => {
    await mount();
    fireEvent.click(screen.getByRole("button", { name: "Calendar" }));
    expect(heading()).toHaveTextContent("Calendar");
    expect(screen.getByRole("button", { name: "Calendar" })).toHaveAttribute("aria-current", "page");
  });

  it("the Privacy item shows the pending-profile badge", async () => {
    await mount("idle", 2);
    const privacy = screen.getByRole("button", { name: /Privacy/ });
    expect(within(privacy).getByLabelText("2 pending")).toHaveTextContent("2");
  });

  it("hides the badge at zero pending profiles", async () => {
    await mount("idle", 0);
    expect(screen.queryByLabelText(/pending/)).toBeNull();
  });

  it("the view survives a phase change", async () => {
    await mount();
    await key({ key: "3", ctrlKey: true });
    expect(heading()).toHaveTextContent("Costs");
    act(() => bridge.emit("session", session("summarizing", 5)));
    await flush();
    expect(heading()).toHaveTextContent("Costs");
  });
});

describe("Shell shortcuts", () => {
  it("Ctrl+1..4 switch views", async () => {
    await mount();
    for (const [k, name] of [
      ["2", "Privacy"],
      ["3", "Costs"],
      ["4", "Calendar"],
      ["1", "Live Workspace"],
    ] as const) {
      await key({ key: k, ctrlKey: true });
      expect(heading()).toHaveTextContent(name);
    }
  });

  it("Ctrl+Shift+S starts when idle and stops when recording", async () => {
    await mount("idle");
    await key({ key: "S", ctrlKey: true, shiftKey: true });
    expect(bridge.calls.map((c) => c.cmd)).toContain("start_session");
    expect(bridge.calls.map((c) => c.cmd)).not.toContain("stop_and_summarize");
    // The `session` event the command causes moves the phase to recording.
    act(() => bridge.emit("session", session("recording", 2)));
    await flush();
    await key({ key: "S", ctrlKey: true, shiftKey: true });
    expect(bridge.calls.map((c) => c.cmd)).toContain("stop_and_summarize");
  });

  it("Ctrl+Shift+S stops a paused session and does nothing while summarizing", async () => {
    await mount("paused");
    await key({ key: "s", ctrlKey: true, shiftKey: true });
    expect(bridge.calls.filter((c) => c.cmd === "stop_and_summarize")).toHaveLength(1);
    act(() => bridge.emit("session", session("summarizing", 4)));
    await flush();
    await key({ key: "s", ctrlKey: true, shiftKey: true });
    expect(bridge.calls.filter((c) => c.cmd === "stop_and_summarize")).toHaveLength(1);
    expect(bridge.calls.map((c) => c.cmd)).not.toContain("start_session");
  });

  it("Ctrl+, opens Settings and Escape closes it", async () => {
    await mount();
    await key({ key: ",", ctrlKey: true });
    expect(screen.getByRole("dialog", { name: "Settings" })).toBeInTheDocument();
    await key({ key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("Escape leaves the Settings sheet open while a modal is open on top", async () => {
    await mount();
    await key({ key: ",", ctrlKey: true });
    // A second dialog (the notice modal) is not Shell's to dismiss.
    const modal = document.createElement("div");
    modal.setAttribute("role", "dialog");
    modal.setAttribute("aria-modal", "true");
    modal.setAttribute("aria-label", "Other");
    document.body.append(modal);
    const wrapper = screen.getByRole("status").parentElement!;
    wrapper.setAttribute("inert", "");
    await key({ key: "Escape" });
    expect(screen.getByRole("dialog", { name: "Settings", hidden: true })).toBeInTheDocument();
    modal.remove();
  });

  it("Ctrl+W calls close, not hide", async () => {
    await mount();
    await key({ key: "w", ctrlKey: true });
    expect(windowMock.close).toHaveBeenCalledTimes(1);
    expect(windowMock.hide).not.toHaveBeenCalled();
  });

  it("a registered copyForEmail handler runs on Ctrl+Shift+C and an unregistered one does nothing", async () => {
    await mount();
    const handler = vi.fn();
    await key({ key: "C", ctrlKey: true, shiftKey: true });
    expect(handler).not.toHaveBeenCalled();
    const hook = renderHook(() => useShortcut("copyForEmail", handler));
    await key({ key: "C", ctrlKey: true, shiftKey: true });
    expect(handler).toHaveBeenCalledTimes(1);
    hook.unmount();
    await key({ key: "C", ctrlKey: true, shiftKey: true });
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("shortcuts do not fire while typing in a text field, except Escape", async () => {
    await mount();
    const field = document.createElement("input");
    document.body.append(field);
    field.focus();
    await key({ key: "2", ctrlKey: true }, field);
    await key({ key: "S", ctrlKey: true, shiftKey: true }, field);
    await key({ key: "w", ctrlKey: true }, field);
    expect(heading()).toHaveTextContent("Live Workspace");
    expect(bridge.calls.map((c) => c.cmd)).not.toContain("start_session");
    expect(windowMock.close).not.toHaveBeenCalled();
    await key({ key: ",", ctrlKey: true });
    await key({ key: "Escape" }, field);
    expect(screen.queryByRole("dialog")).toBeNull();
    field.remove();
  });

  it("ignores keys without Ctrl and keys with Alt", async () => {
    await mount();
    await key({ key: "2" });
    await key({ key: "2", ctrlKey: true, altKey: true });
    expect(heading()).toHaveTextContent("Live Workspace");
  });
});
