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

  it("notice commands call their snake_case names with the Rust argument keys", async () => {
    for (const cmd of [
      "get_notices",
      "dismiss_notice",
      "notice_action",
      "discard_spilled",
      "open_link",
    ]) {
      mock.handle(cmd, () => null);
    }
    await commands.getNotices();
    await commands.dismissNotice("frames_lost");
    await commands.noticeAction("keystore_locked");
    await commands.discardSpilled();
    await commands.openLink("openrouter_credits");
    expect(mock.calls).toEqual([
      { cmd: "get_notices" },
      { cmd: "dismiss_notice", args: { id: "frames_lost" } },
      { cmd: "notice_action", args: { id: "keystore_locked" } },
      { cmd: "discard_spilled" },
      { cmd: "open_link", args: { id: "openrouter_credits" } },
    ]);
  });

  it("a rejected command surfaces the CommandError", async () => {
    mock.handle("start_session", () => {
      throw { code: "degraded", message: "Recording needs the WorkLens GNOME Shell extension." };
    });
    await expect(commands.startSession()).rejects.toMatchObject({ code: "degraded" });
  });
});
