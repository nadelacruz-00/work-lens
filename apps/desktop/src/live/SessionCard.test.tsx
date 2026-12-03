import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NavProvider } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { mockWidth, sessionView } from "../test/session-fixture";
import { SessionCard } from "./SessionCard";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const names = () => screen.getAllByRole("button").map((b) => `${b.textContent}${(b as HTMLButtonElement).disabled ? "!" : ""}`);

async function mount(view = sessionView()) {
  bridge.handle("get_status", () => view);
  render(
    <NavProvider>
      <NoticeHost>
        <SessionCard />
      </NoticeHost>
    </NavProvider>,
  );
  await flush();
}

beforeEach(() => {
  bridge = installBridgeMock();
  mockWidth(1440);
});
afterEach(() => {
  bridge.reset();
  vi.useRealTimers();
});

describe("SessionCard", () => {
  it("session card buttons per phase", async () => {
    await mount();
    expect(screen.getByText("Not recording")).toBeInTheDocument();
    expect(names()).toEqual(["Start recording"]);
  });

  it("recording shows elapsed, Stop and Pause", async () => {
    await mount(sessionView({ phase: "recording", startedAtMs: Date.now() - 125 * 60_000 }));
    expect(screen.getByText("Recording")).toBeInTheDocument();
    expect(screen.getByTestId("elapsed")).toHaveTextContent("2h 5m");
    expect(names()).toEqual(["Stop & Summarize", "Pause \u25be"]);
  });

  it("paused and summarising show their words and buttons", async () => {
    const until = new Date(2025, 9, 24, 14, 5).getTime();
    await mount(sessionView({ phase: "paused", pausedUntilMs: until }));
    expect(screen.getByText("Paused until 14:05")).toBeInTheDocument();
    expect(names()).toEqual(["Resume", "Stop & Summarize"]);
  });

  it("plain pause and summarising", async () => {
    await mount(sessionView({ phase: "paused" }));
    expect(screen.getByText("Paused")).toBeInTheDocument();
  });

  it("summarising disables both buttons", async () => {
    await mount(sessionView({ phase: "summarizing" }));
    expect(screen.getByText("Summarising")).toBeInTheDocument();
    expect(names()).toEqual(["Stop & Summarize!", "Pause ▾!"]);
  });

  it("double-click Stop calls stop once", async () => {
    bridge.handle("stop_and_summarize", () => sessionView({ rev: 2, phase: "summarizing" }));
    await mount(sessionView({ phase: "recording", startedAtMs: Date.now() }));
    const stop = screen.getByRole("button", { name: "Stop & Summarize" });
    fireEvent.click(stop);
    fireEvent.click(stop);
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "stop_and_summarize")).toHaveLength(1);
    // Still waiting for the session event.
    expect(stop).toBeDisabled();
    act(() => bridge.emit("session", sessionView({ rev: 2, phase: "summarizing" })));
    await flush();
    expect(screen.getByText("Summarising")).toBeInTheDocument();
  });

  it("a failed command frees the button", async () => {
    bridge.handle("start_session", () => Promise.reject({ code: "invalid_transition", message: "x" }));
    await mount();
    fireEvent.click(screen.getByRole("button", { name: "Start recording" }));
    await flush();
    expect(screen.getByRole("button", { name: "Start recording" })).toBeEnabled();
  });

  it("Pause for 15 minutes passes now + 900000", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
    vi.setSystemTime(new Date(2025, 9, 24, 12, 0));
    const now = Date.now();
    bridge.handle("pause_session", () => sessionView({ rev: 2, phase: "paused" }));
    await mount(sessionView({ phase: "recording", startedAtMs: now }));
    fireEvent.click(screen.getByRole("button", { name: /^Pause/ }));
    expect(within(screen.getByRole("group", { name: "Pause options" })).getAllByRole("button").map((i) => i.textContent)).toEqual([
      "Pause",
      "Pause for 15 minutes",
      "Pause for 1 hour",
    ]);
    fireEvent.click(screen.getByRole("button", { name: "Pause for 15 minutes" }));
    await flush();
    expect(bridge.calls.find((c) => c.cmd === "pause_session")).toEqual({
      cmd: "pause_session",
      args: { untilMs: now + 900_000 },
    });
  });

  it("Pause and Pause for 1 hour", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
    const now = Date.now();
    bridge.handle("pause_session", () => sessionView({ rev: 2, phase: "paused" }));
    await mount(sessionView({ phase: "recording", startedAtMs: now }));
    fireEvent.click(screen.getByRole("button", { name: /^Pause/ }));
    fireEvent.click(screen.getByRole("button", { name: "Pause for 1 hour" }));
    await flush();
    expect(bridge.calls.find((c) => c.cmd === "pause_session")?.args).toEqual({ untilMs: now + 3_600_000 });
  });

  it("degraded disables Start and says why; Stop stays enabled for a running session", async () => {
    await mount(sessionView({ degraded: true }));
    expect(screen.getByRole("button", { name: "Start recording" })).toBeDisabled();
    expect(screen.getByText("Recording needs the Accessibility and Screen Recording permissions.")).toBeInTheDocument();
  });

  it("degraded keeps Stop enabled while recording", async () => {
    await mount(sessionView({ degraded: true, phase: "recording", startedAtMs: Date.now() }));
    expect(screen.getByRole("button", { name: "Stop & Summarize" })).toBeEnabled();
  });

  describe("pause disclosure", () => {
    const open = async () => {
      await mount(sessionView({ phase: "recording", startedAtMs: Date.now() }));
      const trigger = screen.getByRole("button", { name: /^Pause/ });
      fireEvent.click(trigger);
      return trigger;
    };

    it("opens with the first item focused and aria wiring", async () => {
      const trigger = await open();
      expect(trigger).toHaveAttribute("aria-expanded", "true");
      expect(trigger.getAttribute("aria-controls")).toBe(screen.getByRole("group", { name: "Pause options" }).id);
      expect(screen.getByRole("button", { name: "Pause" })).toHaveFocus();
    });

    it("Escape closes it and returns focus to the trigger", async () => {
      const trigger = await open();
      fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
      expect(screen.queryByRole("group", { name: "Pause options" })).toBeNull();
      expect(trigger).toHaveAttribute("aria-expanded", "false");
      expect(trigger).toHaveFocus();
    });

    it("an outside click closes it", async () => {
      await open();
      fireEvent.mouseDown(document.body);
      expect(screen.queryByRole("group", { name: "Pause options" })).toBeNull();
    });
  });
});
