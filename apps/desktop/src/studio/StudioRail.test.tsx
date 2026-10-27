import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { sessionView } from "../test/session-fixture";
import { StudioRail } from "./StudioRail";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const at = new Date(2025, 9, 23, 17, 42).getTime();

async function mount(node: React.ReactNode, view = sessionView()) {
  bridge.handle("get_status", () => view);
  render(<NoticeHost>{node}</NoticeHost>);
  await flush();
}

beforeEach(() => {
  bridge = installBridgeMock();
});
afterEach(() => bridge.reset());

describe("StudioRail", () => {
  it("empty rail copy and the yesterday line, singular and plural", async () => {
    const onAddTask = vi.fn();
    await mount(<StudioRail mode="recording" yesterday={{ finalizedAtMs: at, projects: 3 }} onAddTask={onAddTask} />);
    expect(screen.getByText("Nothing recorded yet today")).toBeInTheDocument();
    expect(screen.getByText("Start a session and WorkLens drafts your end-of-day report here.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Start recording" })).toBeInTheDocument();
    expect(screen.getByText("Yesterday: finalized 17:42 · 3 projects")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Add offline task" }));
    expect(onAddTask).toHaveBeenCalledOnce();
  });

  it("singular project", async () => {
    await mount(<StudioRail mode="recording" yesterday={{ finalizedAtMs: at, projects: 1 }} />);
    expect(screen.getByText("Yesterday: finalized 17:42 · 1 project")).toBeInTheDocument();
  });

  it("no yesterday line without a finalized report", async () => {
    await mount(<StudioRail mode="recording" />);
    expect(screen.queryByText(/^Yesterday/)).toBeNull();
  });

  it("recording says the draft appears when you stop", async () => {
    await mount(<StudioRail mode="recording" />, sessionView({ phase: "recording", startedAtMs: 1 }));
    expect(screen.getByText("Draft appears when you stop")).toBeInTheDocument();
    expect(screen.queryByText("Nothing recorded yet today")).toBeNull();
  });

  it("double-click Start in the rail sends one start_session", async () => {
    bridge.handle("start_session", () => sessionView({ rev: 2, phase: "recording" }));
    await mount(<StudioRail mode="recording" />);
    const start = screen.getByRole("button", { name: "Start recording" });
    fireEvent.click(start);
    fireEvent.click(start);
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "start_session")).toHaveLength(1);
  });

  it("progress line reads batch k of n and Cancel calls cancel_summary", async () => {
    vi.useFakeTimers();
    try {
      let progress: { resolved: number; total: number } | null = { resolved: 3, total: 7 };
      bridge.handle("summary_progress", () => progress);
      bridge.handle("cancel_summary", () => null);
      await mount(<StudioRail mode="recording" />, sessionView({ phase: "summarizing", startedAtMs: 1 }));
      const line = screen.getByText("Summarising · batch 3 of 7");
      expect(line.closest("[aria-live]")).toHaveAttribute("aria-live", "polite");
      expect(screen.queryByText("Draft appears when you stop")).toBeNull();
      progress = { resolved: 7, total: 7 };
      await act(async () => {
        vi.advanceTimersByTime(1000);
      });
      expect(screen.getByText("Summarising · writing the draft")).toBeInTheDocument();
      const polls = bridge.calls.filter((c) => c.cmd === "summary_progress").length;
      expect(polls).toBe(2);
      fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
      await flush();
      expect(bridge.calls.filter((c) => c.cmd === "cancel_summary")).toHaveLength(1);
      progress = null;
    } finally {
      vi.useRealTimers();
    }
  });

  it("a failed summary with no draft shows the notice in the empty rail", async () => {
    bridge.handle("regenerate", () => null);
    await mount(
      <StudioRail mode="recording" summary={{ source: "stop", outcome: "failed", draftId: null, error: "server" }} />,
    );
    expect(screen.getByText("Couldn't summarise. Your events are safe.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "regenerate")).toEqual([{ cmd: "regenerate", args: { sessions: null } }]);
  });
});
