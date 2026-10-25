import { beforeEach, describe, expect, it, vi } from "vitest";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import * as commands from "./commands";

vi.mock("./bridge");

let mock: BridgeMock;

beforeEach(() => {
  mock = installBridgeMock();
  mock.reset();
});

describe("commands", () => {
  it("commands.ts wrappers call the snake_case command names", async () => {
    for (const cmd of [
      "get_status",
      "start_session",
      "pause_session",
      "resume_session",
      "stop_and_summarize",
      "cancel_summary",
      "get_header",
      "get_pairing_state",
    ]) {
      mock.handle(cmd, () => null);
    }
    await commands.getStatus();
    await commands.startSession();
    await commands.pauseSession(1_800_000_600_000);
    await commands.pauseSession(null);
    await commands.resumeSession();
    await commands.stopAndSummarize();
    await commands.cancelSummary();
    await commands.getHeader();
    await commands.getPairingState();
    expect(mock.calls).toEqual([
      { cmd: "get_status" },
      { cmd: "start_session" },
      { cmd: "pause_session", args: { untilMs: 1_800_000_600_000 } },
      { cmd: "pause_session", args: { untilMs: null } },
      { cmd: "resume_session" },
      { cmd: "stop_and_summarize" },
      { cmd: "cancel_summary" },
      { cmd: "get_header" },
      { cmd: "get_pairing_state" },
    ]);
  });

  it("a rejected command surfaces the CommandError", async () => {
    mock.handle("start_session", () => {
      throw { code: "degraded", message: "Recording needs the WorkLens GNOME Shell extension." };
    });
    await expect(commands.startSession()).rejects.toMatchObject({ code: "degraded" });
  });
});
