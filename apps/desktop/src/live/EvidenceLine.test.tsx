import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EvidenceView } from "../ipc/types";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { EvidenceLine } from "./EvidenceLine";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const AT = new Date(2025, 9, 24, 10, 5).getTime();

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

beforeEach(() => {
  bridge = installBridgeMock();
});
afterEach(() => bridge.reset());

async function show(phase: string, evidence: EvidenceView) {
  bridge.handle("get_status", () => session(phase));
  bridge.handle("get_evidence", () => evidence);
  const view = render(<EvidenceLine />);
  await flush();
  return view;
}

describe("EvidenceLine", () => {
  it.each<[string, EvidenceView, string]>([
    ["captured", { kind: "captured", atMs: AT, app: "Nautilus", profile: null }, "Last capture 10:05 · Nautilus"],
    [
      "captured with a profile",
      { kind: "captured", atMs: AT, app: "Firefox", profile: "Client A" },
      "Last capture 10:05 · Firefox · Client A profile",
    ],
    ["captured without an app", { kind: "captured", atMs: AT, app: null, profile: null }, "Last capture 10:05"],
    ["hidden no_work_signal", { kind: "hidden", reason: "no_work_signal" }, "Hidden · no work-profile signal"],
    ["hidden not_approved", { kind: "hidden", reason: "not_approved" }, "Hidden · not approved"],
    ["hidden helper_offline", { kind: "hidden", reason: "helper_offline" }, "Hidden · helper offline"],
    ["hidden hidden_app", { kind: "hidden", reason: "hidden_app" }, "Hidden · hidden app"],
    ["hidden self", { kind: "hidden", reason: "self" }, "Hidden · WorkLens"],
    ["waiting", { kind: "waiting" }, "Waiting for the first capture"],
    ["away", { kind: "away", sinceMs: AT }, "Away since 10:05"],
    ["paused keystore", { kind: "paused", reason: "keystore_locked" }, "Capture paused · keystore locked"],
    ["paused no key", { kind: "paused", reason: "key_missing" }, "Capture paused · no API key"],
    ["paused rejected", { kind: "paused", reason: "key_rejected" }, "Capture paused · API key rejected"],
    ["paused cap", { kind: "paused", reason: "spending_cap" }, "Capture paused · spending cap reached"],
    ["paused disk", { kind: "paused", reason: "disk_full" }, "Capture paused · disk full"],
  ])("one evidence string per kind: %s", async (_name, evidence, text) => {
    await show("recording", evidence);
    expect(screen.getByText(text)).toBeInTheDocument();
  });

  it("evidence line is aria-live polite and hidden when idle", async () => {
    const idle = await show("idle", { kind: "waiting" });
    expect(idle.container).toBeEmptyDOMElement();
    expect(bridge.calls.some((c) => c.cmd === "get_evidence")).toBe(false);
    idle.unmount();

    await show("recording", { kind: "waiting" });
    const line = screen.getByText("Waiting for the first capture");
    expect(line).toHaveAttribute("aria-live", "polite");
  });

  it("shows while paused and renders no line for nothing", async () => {
    const paused = await show("paused", { kind: "paused", reason: "disk_full" });
    expect(screen.getByText("Capture paused · disk full")).toBeInTheDocument();
    paused.unmount();
    const none = await show("recording", { kind: "nothing" });
    expect(none.container.textContent).toBe("");
  });

  it("long hostile profile names render as inert text", async () => {
    const profile = `<script>alert(1)</script>${"x".repeat(1024)}\u{1F680}שלום`;
    const { container } = await show("recording", { kind: "captured", atMs: AT, app: "Firefox", profile });
    expect(container.querySelector("script")).toBeNull();
    expect(container.textContent).toContain("<script>alert(1)</script>");
  });

  it("refreshes every 5 s while active", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      await show("recording", { kind: "waiting" });
      const calls = () => bridge.calls.filter((c) => c.cmd === "get_evidence").length;
      expect(calls()).toBe(1);
      await act(async () => {
        vi.advanceTimersByTime(5000);
      });
      expect(calls()).toBe(2);
    } finally {
      vi.useRealTimers();
    }
  });
});
