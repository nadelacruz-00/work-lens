import { describe, expect, it } from "vitest";
import type { Phase, SessionView } from "../ipc/types";
import { workspaceMode } from "./workspaceMode";

const view = (phase: Phase): SessionView => ({
  rev: 1,
  phase,
  sessionId: null,
  startedAtMs: null,
  pausedUntilMs: null,
  away: null,
  capturePaused: [],
  degraded: false,
  linking: false,
});

describe("workspaceMode", () => {
  it("workspaceMode table", () => {
    const phases: Phase[] = ["idle", "recording", "paused", "summarizing"];
    for (const phase of phases) {
      for (const hasDraft of [false, true]) {
        const expected = phase === "idle" && hasDraft ? "reviewing" : "recording";
        expect(workspaceMode(view(phase), hasDraft), `${phase} ${hasDraft}`).toBe(expected);
      }
    }
  });
});
