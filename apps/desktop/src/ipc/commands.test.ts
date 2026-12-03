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

  it("studio commands call their snake_case names with the Rust argument keys", async () => {
    for (const cmd of [
      "get_studio",
      "get_client_sections",
      "get_personal",
      "save_draft",
      "regenerate",
      "cancel_regenerate",
      "set_yesterday_ref",
      "reset_yesterday_ref",
      "copy_for_email",
      "export_markdown",
      "mark_as_sent",
      "unmark_today",
      "summary_progress",
      "assign_title",
    ]) {
      mock.handle(cmd, () => null);
    }
    const item = { text: "Shipped", projectId: 1 };
    await commands.getStudio();
    await commands.getClientSections(7, "project");
    await commands.getPersonal(7);
    await commands.saveDraft(7, [item], [], []);
    await commands.regenerate([3, 4]);
    await commands.regenerate(null);
    await commands.cancelRegenerate();
    await commands.setYesterdayRef("Done: x");
    await commands.resetYesterdayRef();
    await commands.copyForEmail(7, "personal", "status");
    await commands.exportMarkdown(7, "client", "project", "/tmp/r.md");
    await commands.markAsSent(7);
    await commands.unmarkToday();
    await commands.summaryProgress();
    await commands.assignTitle("Quarterly plan", 2);
    expect(mock.calls).toEqual([
      { cmd: "get_studio" },
      { cmd: "get_client_sections", args: { draftId: 7, group: "project" } },
      { cmd: "get_personal", args: { draftId: 7 } },
      { cmd: "save_draft", args: { draftId: 7, done: [item], inProgress: [], upNext: [] } },
      { cmd: "regenerate", args: { sessions: [3, 4] } },
      { cmd: "regenerate", args: { sessions: null } },
      { cmd: "cancel_regenerate" },
      { cmd: "set_yesterday_ref", args: { text: "Done: x" } },
      { cmd: "reset_yesterday_ref" },
      { cmd: "copy_for_email", args: { draftId: 7, view: "personal", group: "status" } },
      { cmd: "export_markdown", args: { draftId: 7, view: "client", group: "project", path: "/tmp/r.md" } },
      { cmd: "mark_as_sent", args: { draftId: 7 } },
      { cmd: "unmark_today" },
      { cmd: "summary_progress" },
      { cmd: "assign_title", args: { title: "Quarterly plan", projectId: 2 } },
    ]);
  });

  it("getCalendar calls get_calendar with the mode and anchor", async () => {
    mock.handle("get_calendar", () => null);
    await commands.getCalendar("month", "2025-10-24");
    expect(mock.calls).toEqual([{ cmd: "get_calendar", args: { mode: "month", anchor: "2025-10-24" } }]);
  });

  it("diagnostics commands call their snake_case names with the Rust argument keys", async () => {
    mock.handle("get_diagnostics", () => null);
    mock.handle("export_diagnostics", () => null);
    await commands.getDiagnostics();
    await commands.exportDiagnostics("/home/user/worklens-diagnostics-2026-10-27.zip");
    expect(mock.calls).toEqual([
      { cmd: "get_diagnostics" },
      { cmd: "export_diagnostics", args: { path: "/home/user/worklens-diagnostics-2026-10-27.zip" } },
    ]);
  });

  it("a rejected command surfaces the CommandError", async () => {
    mock.handle("start_session", () => {
      throw { code: "degraded", message: "Recording needs the Accessibility and Screen Recording permissions." };
    });
    await expect(commands.startSession()).rejects.toMatchObject({ code: "degraded" });
  });
});
