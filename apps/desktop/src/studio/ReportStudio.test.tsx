import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { pickMarkdownPath } from "../ipc/bridge";
import type { DraftView, SectionView, StudioView, SummaryEvent } from "../ipc/types";
import { matchShortcut, runShortcut } from "../layout/shortcuts";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { ExportBar } from "./ExportBar";
import { ReportStudio, resetRevealsForTests } from "./ReportStudio";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const at = new Date(2025, 9, 23, 17, 42).getTime();
const nine = new Date(2025, 9, 23, 9, 0).getTime();
const noon = new Date(2025, 9, 23, 12, 30).getTime();
const two = new Date(2025, 9, 23, 14, 0).getTime();
const five = new Date(2025, 9, 23, 17, 15).getTime();

const draft = (over: Partial<DraftView> = {}): DraftView => ({
  id: 7,
  createdAtMs: at,
  finalizedAtMs: null,
  done: [{ text: "Shipped the Client A report", projectId: 1 }],
  inProgress: [{ text: "Reviewing Project B", projectId: null }],
  upNext: [],
  projects: [
    { id: 1, name: "Client A" },
    { id: 2, name: "Project B" },
  ],
  ...over,
});

const studio = (over: Partial<StudioView> = {}): StudioView => ({
  day: "2025-10-23",
  draft: draft(),
  regenerating: false,
  yesterdayRef: { text: "Done: planning; In progress: nothing; Up next: nothing", source: "finalized", finalizedAtMs: at },
  sessions: [],
  ...over,
});

const byStatus: SectionView[] = [
  { heading: "Completed", bullets: ["Shipped the Client A report"] },
  { heading: "In Progress", bullets: ["Reviewing Project B"] },
];
const byProject: SectionView[] = [
  { heading: "Client A", bullets: ["Shipped the Client A report"] },
  { heading: "Other", bullets: ["Reviewing Project B"] },
];

let current: StudioView;

function setup(view: StudioView = studio()) {
  current = view;
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  bridge.handle("get_studio", () => current);
  bridge.handle("get_client_sections", (a: { group: string }) => (a.group === "status" ? byStatus : byProject));
  bridge.handle("get_personal", () => ({
    projects: [
      { id: 1, name: "Client A", minutes: 150, percent: 75 },
      { id: null, name: "Unassigned", minutes: 50, percent: 25 },
    ],
    unassignedTitles: ["Quarterly plan"],
    hiddenMinutes: 15,
    awayMinutes: 30,
    workMinutes: 200,
  }));
}

async function mount(summary: SummaryEvent | null = null) {
  const out = render(
    <NoticeHost>
      <ReportStudio summary={summary} />
    </NoticeHost>,
  );
  await flush();
  await flush();
  return out;
}

const calls = (cmd: string) => bridge.calls.filter((c) => c.cmd === cmd);
const button = (name: string) => screen.getByRole("button", { name });

function reducedMotion(reduce: boolean) {
  window.matchMedia = ((query: string) => ({
    matches: reduce && query.includes("prefers-reduced-motion"),
    media: query,
    addEventListener: () => {},
    removeEventListener: () => {},
  })) as unknown as typeof window.matchMedia;
}

beforeEach(() => {
  bridge = installBridgeMock();
  resetRevealsForTests();
  reducedMotion(false);
  setup();
});
afterEach(() => {
  bridge.reset();
  vi.mocked(pickMarkdownPath).mockReset();
});

describe("ReportStudio", () => {
  it("reviewing opens Client by status", async () => {
    await mount();
    expect(screen.getByRole("radio", { name: "Client" })).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("radio", { name: "By Status" })).toHaveAttribute("aria-checked", "true");
    expect(calls("get_client_sections")).toEqual([{ cmd: "get_client_sections", args: { draftId: 7, group: "status" } }]);
    expect(screen.getByRole("heading", { name: "Completed" })).toBeInTheDocument();
    expect(screen.getByText("Shipped the Client A report")).toBeInTheDocument();
    expect(button("Copy for Email")).toBeEnabled();
    expect(button("Export Markdown")).toBeEnabled();
    expect(button("Mark as sent")).toBeEnabled();
  });

  it("Personal toggle shows durations", async () => {
    await mount();
    fireEvent.click(screen.getByRole("radio", { name: "Personal" }));
    await flush();
    expect(calls("get_personal")).toEqual([{ cmd: "get_personal", args: { draftId: 7 } }]);
    expect(screen.getByText("Client A · 2h 30m · 75%")).toBeInTheDocument();
    expect(screen.getByText("Unassigned · 50m · 25%")).toBeInTheDocument();
    expect(screen.getByText("Hidden 15m")).toBeInTheDocument();
    expect(screen.getByText("Away 30m")).toBeInTheDocument();
    expect(screen.queryByRole("radio", { name: "By Status" })).toBeNull();
  });

  it("By Project groups with Other", async () => {
    await mount();
    fireEvent.click(screen.getByRole("radio", { name: "By Project" }));
    await flush();
    expect(calls("get_client_sections").at(-1)).toEqual({
      cmd: "get_client_sections",
      args: { draftId: 7, group: "project" },
    });
    expect(screen.getByRole("heading", { name: "Client A" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Other" })).toBeInTheDocument();
  });

  it("Copy toast names the finalization and the header gains Finalized HH:MM · Unmark", async () => {
    bridge.handle("copy_for_email", () => {
      current = studio({ draft: draft({ finalizedAtMs: at }) });
      return { copied: true, text: null };
    });
    await mount();
    expect(screen.queryByText(/^Finalized/)).toBeNull();
    fireEvent.click(button("Copy for Email"));
    await flush();
    await flush();
    expect(calls("copy_for_email")).toEqual([
      { cmd: "copy_for_email", args: { draftId: 7, view: "client", group: "status" } },
    ]);
    expect(screen.getByText("Copied · saved as today's final")).toBeInTheDocument();
    expect(screen.getByText("Finalized 17:42 ·")).toBeInTheDocument();
    expect(button("Unmark")).toBeInTheDocument();
  });

  it("Unmark calls unmark_today and removes the mark", async () => {
    setup(studio({ draft: draft({ finalizedAtMs: at }) }));
    bridge.handle("unmark_today", () => {
      current = studio();
      return null;
    });
    await mount();
    fireEvent.click(button("Unmark"));
    await flush();
    await flush();
    expect(calls("unmark_today")).toHaveLength(1);
    expect(screen.queryByText(/^Finalized/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Unmark" })).toBeNull();
  });

  it("Copy disabled while regenerating and while edits are unsaved", async () => {
    setup(studio({ regenerating: true }));
    bridge.handle("cancel_regenerate", () => null);
    const first = await mount();
    expect(screen.getByText("Regenerating…")).toBeInTheDocument();
    expect(button("Copy for Email")).toBeDisabled();
    expect(button("Export Markdown")).toBeDisabled();
    expect(button("Mark as sent")).toBeDisabled();
    expect(screen.getByTestId("draft-body")).toHaveStyle({ opacity: "0.5" });
    fireEvent.click(button("Cancel"));
    await flush();
    expect(calls("cancel_regenerate")).toHaveLength(1);

    first.unmount();
    current = studio();
    bridge.handle("save_draft", () => null);
    await mount();
    fireEvent.click(button("Edit"));
    expect(button("Copy for Email")).toBeEnabled();
    fireEvent.change(screen.getByLabelText("Completed item 1"), { target: { value: "Shipped the edited report" } });
    expect(button("Copy for Email")).toBeDisabled();
    fireEvent.click(button("Save"));
    await flush();
    await flush();
    expect(calls("save_draft")).toEqual([
      {
        cmd: "save_draft",
        args: {
          draftId: 7,
          done: [{ text: "Shipped the edited report", projectId: 1 }],
          inProgress: [{ text: "Reviewing Project B", projectId: null }],
          upNext: [],
        },
      },
    ]);
    expect(button("Copy for Email")).toBeEnabled();
  });

  it("the editor adds and removes items", async () => {
    bridge.handle("save_draft", () => null);
    await mount();
    fireEvent.click(button("Edit"));
    fireEvent.click(button("Add item to Up Next"));
    fireEvent.change(screen.getByLabelText("Up Next item 1"), { target: { value: "Plan the Example Corp call" } });
    fireEvent.click(button("Remove item 1 from In Progress"));
    fireEvent.click(button("Save"));
    await flush();
    expect(calls("save_draft")[0]?.args).toEqual({
      draftId: 7,
      done: [{ text: "Shipped the Client A report", projectId: 1 }],
      inProgress: [],
      upNext: [{ text: "Plan the Example Corp call", projectId: null }],
    });
  });

  it("clipboard fallback panel shows selectable text and Mark as sent", async () => {
    const text = "Completed\n\n- Shipped the Client A report\n";
    bridge.handle("copy_for_email", () => ({ copied: false, text }));
    bridge.handle("mark_as_sent", () => {
      current = studio({ draft: draft({ finalizedAtMs: at }) });
      return null;
    });
    await mount();
    fireEvent.click(button("Copy for Email"));
    await flush();
    expect(screen.queryByText("Copied · saved as today's final")).toBeNull();
    const panel = screen.getByRole("group", { name: "Couldn't reach the clipboard; copy from here" });
    const area = within(panel).getByLabelText<HTMLTextAreaElement>("Report text");
    expect(area.value).toBe(text);
    expect(area).toHaveAttribute("readonly");
    expect(area).toHaveFocus();
    expect([area.selectionStart, area.selectionEnd]).toEqual([0, text.length]);
    fireEvent.click(within(panel).getByRole("button", { name: "Mark as sent" }));
    await flush();
    await flush();
    expect(calls("mark_as_sent")).toEqual([{ cmd: "mark_as_sent", args: { draftId: 7 } }]);
    expect(screen.getByText("Marked as sent · saved as today's final")).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Couldn't reach the clipboard; copy from here" })).toBeNull();
    expect(screen.getByText("Finalized 17:42 ·")).toBeInTheDocument();
  });

  it("an export path core refuses toasts its reason", async () => {
    vi.mocked(pickMarkdownPath).mockResolvedValueOnce("/home/user/report.html");
    bridge.handle("export_markdown", () =>
      Promise.reject({ code: "validation", message: "Save the report as a .md file" }),
    );
    await mount();
    fireEvent.click(button("Export Markdown"));
    await flush();
    await flush();
    expect(screen.getByText("Save the report as a .md file")).toBeInTheDocument();
    expect(screen.queryByText("Exported · saved as today's final")).toBeNull();
    expect(button("Export Markdown")).toBeEnabled();
  });

  it("the clipboard fallback closes when the view, grouping or draft changes", async () => {
    bridge.handle("copy_for_email", () => ({ copied: false, text: "Completed" }));
    const panel = () => screen.queryByRole("group", { name: "Couldn't reach the clipboard; copy from here" });
    await mount();
    fireEvent.click(button("Copy for Email"));
    await flush();
    expect(panel()).not.toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: "By Project" }));
    expect(panel()).toBeNull();
    fireEvent.click(button("Copy for Email"));
    await flush();
    expect(panel()).not.toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: "Personal" }));
    expect(panel()).toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: "Client" }));
    fireEvent.click(button("Copy for Email"));
    await flush();
    expect(panel()).not.toBeNull();
  });

  it("the clipboard fallback closes when the draft changes", async () => {
    bridge.handle("copy_for_email", () => ({ copied: false, text: "Completed" }));
    const panel = () => screen.queryByRole("group", { name: "Couldn't reach the clipboard; copy from here" });
    const bar = (draftId: number) => (
      <NoticeHost>
        <ExportBar draftId={draftId} day="2025-10-23" view="client" group="status" locked={false} unsaved={false} onFinalized={() => {}} />
      </NoticeHost>
    );
    const r = render(bar(7));
    await flush();
    fireEvent.click(button("Copy for Email"));
    await flush();
    expect(panel()).not.toBeNull();
    // A regenerate finished: the old text must not be marked as sent on the new draft.
    r.rerender(bar(8));
    expect(panel()).toBeNull();
  });

  it("export uses the dialog path and toasts", async () => {
    vi.mocked(pickMarkdownPath).mockResolvedValueOnce(null).mockResolvedValueOnce("/home/user/report.md");
    bridge.handle("export_markdown", () => null);
    await mount();
    fireEvent.click(button("Export Markdown"));
    await flush();
    expect(pickMarkdownPath).toHaveBeenCalledWith("worklens-2025-10-23.md", "Markdown");
    expect(calls("export_markdown")).toHaveLength(0);
    fireEvent.click(button("Export Markdown"));
    await flush();
    await flush();
    expect(calls("export_markdown")).toEqual([
      {
        cmd: "export_markdown",
        args: { draftId: 7, view: "client", group: "status", path: "/home/user/report.md" },
      },
    ]);
    expect(screen.getByText("Exported · saved as today's final")).toBeInTheDocument();
  });

  it("failed summary keeps the draft and offers Retry", async () => {
    bridge.handle("regenerate", () => {
      current = studio({ regenerating: true });
      return null;
    });
    await mount({ source: "stop", outcome: "failed", draftId: null, error: "server" });
    expect(screen.getByText("Couldn't summarise. Your events are safe.")).toBeInTheDocument();
    expect(screen.getByText("Shipped the Client A report")).toBeInTheDocument();
    fireEvent.click(button("Retry"));
    await flush();
    await flush();
    expect(calls("regenerate")).toEqual([{ cmd: "regenerate", args: { sessions: null } }]);
    // The studio reloads: the run shows and nothing can finalize meanwhile.
    expect(screen.getByText("Regenerating…")).toBeInTheDocument();
    expect(screen.getByTestId("draft-body")).toHaveStyle({ opacity: "0.5" });
    expect(button("Copy for Email")).toBeDisabled();
    expect(button("Export Markdown")).toBeDisabled();
    expect(button("Mark as sent")).toBeDisabled();
    expect(runShortcut("copyForEmail")).toBe(false);
    expect(screen.queryByText("Couldn't summarise. Your events are safe.")).toBeNull();
  });

  it("Regenerate reloads the studio and locks the export bar", async () => {
    bridge.handle("regenerate", () => {
      current = studio({ regenerating: true });
      return null;
    });
    await mount();
    fireEvent.click(button("Regenerate"));
    await flush();
    await flush();
    expect(screen.getByText("Regenerating…")).toBeInTheDocument();
    expect(button("Copy for Email")).toBeDisabled();
    expect(button("Regenerate")).toBeDisabled();
  });

  it("Regenerate and Retry are off while edits are unsaved", async () => {
    await mount({ source: "stop", outcome: "failed", draftId: null, error: "server" });
    fireEvent.click(button("Edit"));
    expect(button("Regenerate")).toBeEnabled();
    expect(button("Retry")).toBeEnabled();
    fireEvent.change(screen.getByLabelText("Completed item 1"), { target: { value: "Edited" } });
    expect(button("Regenerate")).toBeDisabled();
    expect(button("Retry")).toBeDisabled();
  });

  it("Yesterday's Ref saves on blur and Reset appears for an override", async () => {
    bridge.handle("set_yesterday_ref", () => {
      current = studio({ yesterdayRef: { text: "Done: edited", source: "override", finalizedAtMs: null } });
      return null;
    });
    bridge.handle("reset_yesterday_ref", () => {
      current = studio();
      return null;
    });
    await mount();
    expect(screen.queryByRole("button", { name: "Reset to finalized" })).toBeNull();
    const ref = screen.getByLabelText<HTMLTextAreaElement>("Yesterday's Ref");
    expect(ref.value).toBe("Done: planning; In progress: nothing; Up next: nothing");
    fireEvent.change(ref, { target: { value: "Done: edited" } });
    expect(calls("set_yesterday_ref")).toHaveLength(0);
    fireEvent.blur(ref);
    await flush();
    await flush();
    expect(calls("set_yesterday_ref")).toEqual([{ cmd: "set_yesterday_ref", args: { text: "Done: edited" } }]);
    fireEvent.click(button("Reset to finalized"));
    await flush();
    await flush();
    expect(calls("reset_yesterday_ref")).toHaveLength(1);
    expect(screen.getByLabelText<HTMLTextAreaElement>("Yesterday's Ref").value).toBe(
      "Done: planning; In progress: nothing; Up next: nothing",
    );
    expect(screen.queryByRole("button", { name: "Reset to finalized" })).toBeNull();
  });

  it("Merge Day sends the checked session ids", async () => {
    setup(
      studio({
        sessions: [
          { id: 3, startedAtMs: nine, endedAtMs: noon },
          { id: 4, startedAtMs: two, endedAtMs: five },
        ],
      }),
    );
    bridge.handle("regenerate", () => null);
    await mount();
    const first = screen.getByRole("checkbox", { name: "09:00–12:30" });
    const second = screen.getByRole("checkbox", { name: "14:00–17:15" });
    expect(first).toHaveAttribute("aria-checked", "true");
    expect(second).toHaveAttribute("aria-checked", "true");
    fireEvent.click(button("Regenerate"));
    await flush();
    expect(calls("regenerate").at(-1)?.args).toEqual({ sessions: null });
    fireEvent.click(first);
    fireEvent.click(button("Regenerate"));
    await flush();
    expect(calls("regenerate").at(-1)?.args).toEqual({ sessions: [4] });
    fireEvent.click(second);
    expect(button("Regenerate")).toBeDisabled();
  });

  it("no Merge Day list for a single session", async () => {
    setup(studio({ sessions: [{ id: 3, startedAtMs: nine, endedAtMs: noon }] }));
    await mount();
    expect(screen.queryByText("Merge Day")).toBeNull();
  });

  it("drag and select both assign an unassigned title", async () => {
    bridge.handle("assign_title", () => null);
    await mount();
    fireEvent.click(screen.getByRole("radio", { name: "Personal" }));
    await flush();
    const data: Record<string, string> = {};
    const dataTransfer = {
      setData: (type: string, value: string) => {
        data[type] = value;
      },
      getData: (type: string) => data[type] ?? "",
      effectAllowed: "",
      dropEffect: "",
      types: [] as string[],
    };
    const chip = screen.getByText("Quarterly plan");
    expect(chip.closest("[draggable]")).toHaveAttribute("draggable", "true");
    fireEvent.dragStart(chip, { dataTransfer });
    const row = screen.getByText("Client A · 2h 30m · 75%");
    fireEvent.dragOver(row, { dataTransfer });
    fireEvent.drop(row, { dataTransfer });
    await flush();
    expect(calls("assign_title")).toEqual([{ cmd: "assign_title", args: { title: "Quarterly plan", projectId: 1 } }]);
    expect(screen.getByText("Rule saved")).toBeInTheDocument();

    // Dropping on Unassigned does nothing.
    fireEvent.dragStart(chip, { dataTransfer });
    fireEvent.drop(screen.getByText("Unassigned · 50m · 25%"), { dataTransfer });
    await flush();
    expect(calls("assign_title")).toHaveLength(1);

    const select = screen.getByLabelText("Assign Quarterly plan to a project");
    expect(within(select).getByRole("option", { name: "Assign to…" })).toBeInTheDocument();
    fireEvent.change(select, { target: { value: "2" } });
    await flush();
    expect(calls("assign_title").at(-1)?.args).toEqual({ title: "Quarterly plan", projectId: 2 });
  });

  it("Ctrl+Shift+C copies only when a draft is shown", async () => {
    const onKey = (e: KeyboardEvent) => {
      if (matchShortcut(e) === "copyForEmail" && runShortcut("copyForEmail")) e.preventDefault();
    };
    document.addEventListener("keydown", onKey);
    try {
      bridge.handle("copy_for_email", () => ({ copied: true, text: null }));
      setup(studio({ draft: null }));
      bridge.handle("copy_for_email", () => ({ copied: true, text: null }));
      const empty = await mount();
      fireEvent.keyDown(document, { key: "C", ctrlKey: true, shiftKey: true });
      await flush();
      expect(calls("copy_for_email")).toHaveLength(0);
      empty.unmount();

      current = studio();
      await mount();
      fireEvent.keyDown(document, { key: "C", ctrlKey: true, shiftKey: true });
      await flush();
      expect(calls("copy_for_email")).toHaveLength(1);
      expect(screen.getByText("Copied · saved as today's final")).toBeInTheDocument();
    } finally {
      document.removeEventListener("keydown", onKey);
    }
  });

  it("the shortcut is off while Copy is disabled", async () => {
    setup(studio({ regenerating: true }));
    await mount();
    expect(runShortcut("copyForEmail")).toBe(false);
  });

  it("reveals the sections after a Stop, staggered", async () => {
    await mount({ source: "stop", outcome: "drafted", draftId: 7, error: null });
    const completed = screen.getByRole("heading", { name: "Completed" }).parentElement;
    const inProgress = screen.getByRole("heading", { name: "In Progress" }).parentElement;
    expect(completed).toHaveClass("wl-reveal");
    expect(completed?.style.getPropertyValue("--wl-stagger")).toBe("0");
    expect(inProgress?.style.getPropertyValue("--wl-stagger")).toBe("1");
  });

  it("the reveal plays once per draft", async () => {
    const stop: SummaryEvent = { source: "stop", outcome: "drafted", draftId: 7, error: null };
    const first = await mount(stop);
    expect(screen.getByRole("heading", { name: "Completed" }).parentElement).toHaveClass("wl-reveal");
    first.unmount();
    // Leaving the Live view and coming back.
    await mount(stop);
    expect(screen.getByRole("heading", { name: "Completed" }).parentElement).not.toHaveClass("wl-reveal");
  });

  it("no reveal on an ordinary open", async () => {
    await mount();
    expect(screen.getByRole("heading", { name: "Completed" }).parentElement).not.toHaveClass("wl-reveal");
  });

  it("reduced motion turns the reveal into a fade", async () => {
    reducedMotion(true);
    await mount({ source: "stop", outcome: "drafted", draftId: 7, error: null });
    const completed = screen.getByRole("heading", { name: "Completed" }).parentElement;
    expect(completed).not.toHaveClass("wl-reveal");
    expect(completed).toHaveClass("wl-fade");
    expect(completed?.style.getPropertyValue("--wl-stagger")).toBe("");
  });

  it("renders a golden draft as text nodes", async () => {
    const hostile = '<img src=x onerror="alert(1)"><script>alert(2)</script> **bold** <b>tag</b>';
    bridge.handle("get_client_sections", () => [{ heading: "<h1>Client A</h1>", bullets: [hostile] }]);
    const { container } = await mount();
    expect(screen.getByText(hostile)).toBeInTheDocument();
    expect(screen.getByText("<h1>Client A</h1>")).toBeInTheDocument();
    for (const tag of ["img", "script", "b", "h1"]) {
      expect(container.querySelector(tag), tag).toBeNull();
    }
    expect(container.innerHTML).not.toContain("<script>");
  });
});
