import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NavProvider } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { mockWidth, sessionView } from "../test/session-fixture";
import { OpenRouter } from "../settings/OpenRouter";
import { LiveWorkspace } from "./LiveWorkspace";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});

async function mount(hasDraft = false, view = sessionView(), failed: unknown[] = []) {
  bridge.handle("get_status", () => view);
  bridge.handle("get_day_overview", () => ({ today: "2025-10-24", hasDraft, yesterday: null }));
  bridge.handle("get_feed", () => ({ rows: [], hasEarlier: false, cursor: null }));
  bridge.handle("get_failed_batches", () => failed);
  bridge.handle("get_studio", () => ({
    day: "2025-10-24",
    draft: hasDraft
      ? { id: 7, createdAtMs: 1, finalizedAtMs: null, done: [{ text: "Shipped", projectId: null }], inProgress: [], upNext: [], projects: [] }
      : null,
    regenerating: false,
    yesterdayRef: null,
    sessions: [],
  }));
  bridge.handle("get_client_sections", () => [{ heading: "Completed", bullets: ["Shipped"] }]);
  const out = render(
    <NavProvider>
      <NoticeHost>
        <LiveWorkspace />
      </NoticeHost>
    </NavProvider>,
  );
  await flush();
  return out;
}

beforeEach(() => {
  bridge = installBridgeMock();
});
afterEach(() => bridge.reset());

describe("LiveWorkspace", () => {
  it("recording layout at 1440 and stacked at 1024", async () => {
    mockWidth(1440);
    const full = await mount();
    const root = full.container.querySelector("[data-layout]");
    expect(root).toHaveAttribute("data-layout", "full");
    expect(root).toHaveAttribute("data-mode", "recording");
    expect(root?.className).toContain("grid-cols-[320px_minmax(0,1fr)_280px]");
    full.unmount();

    mockWidth(1024);
    const stacked = await mount();
    const s = stacked.container.querySelector("[data-layout]");
    expect(s).toHaveAttribute("data-layout", "stacked");
    expect(s?.className).toContain("grid-cols-1");
  });

  it("mounts the feed, the offline card and the rail focus button", async () => {
    mockWidth(1440);
    await mount();
    expect(screen.getByRole("region", { name: "Activity" })).toBeInTheDocument();
    const task = screen.getByLabelText("Task");
    screen.getByRole("button", { name: "Add offline task" }).click();
    expect(task).toHaveFocus();
  });

  it("idle with a draft is the reviewing layout", async () => {
    mockWidth(1440);
    const { container } = await mount(true);
    expect(container.querySelector("[data-layout]")).toHaveAttribute("data-mode", "reviewing");
    await flush();
    const studio = screen.getByRole("region", { name: "Report Studio" });
    expect(studio).toHaveTextContent("Shipped");
    expect(screen.getByRole("button", { name: "Copy for Email" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Regenerate" })).toBeInTheDocument();
  });

  it("a configured fallback model offers Use fallback model in both modes", async () => {
    mockWidth(1440);
    bridge.handle("get_openrouter", () => ({ hasKey: true, keyVerified: false, model: "m/main", fallbackModels: ["m/fb"] }));
    for (const hasDraft of [false, true]) {
      const out = await mount(hasDraft, sessionView(), [{ batchId: 4, ordinal: 2, frames: 3 }]);
      await flush();
      expect(screen.getByRole("button", { name: "Use fallback model" })).toBeInTheDocument();
      out.unmount();
    }
  });

  it("saving fallback models in Settings shows Use fallback model without a remount", async () => {
    mockWidth(1440);
    const v = { hasKey: true, keyVerified: false, model: "m/main", fallbackModels: [] as string[] };
    bridge.handle("get_openrouter", () => v);
    bridge.handle("set_models", (a: { model: string; fallbackModels: string[] }) => ({
      ...v,
      model: a.model,
      fallbackModels: a.fallbackModels,
    }));
    const out = await mount(false, sessionView(), [{ batchId: 4, ordinal: 2, frames: 3 }]);
    out.rerender(
      <NavProvider>
        <NoticeHost>
          <LiveWorkspace />
          <OpenRouter />
        </NoticeHost>
      </NavProvider>,
    );
    await flush();
    expect(screen.queryByRole("button", { name: "Use fallback model" })).toBeNull();
    fireEvent.change(screen.getByLabelText("Fallback models"), { target: { value: "m/fb" } });
    fireEvent.click(screen.getByRole("button", { name: "Save models" }));
    await flush();
    expect(screen.getByRole("button", { name: "Use fallback model" })).toBeInTheDocument();
  });

  it("no fallback model hides Use fallback model", async () => {
    mockWidth(1440);
    bridge.handle("get_openrouter", () => ({ hasKey: true, keyVerified: false, model: "m/main", fallbackModels: [] }));
    await mount(false, sessionView(), [{ batchId: 4, ordinal: 2, frames: 3 }]);
    await flush();
    expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Use fallback model" })).toBeNull();
  });

  it("add while idle reloads the feed", async () => {
    mockWidth(1440);
    bridge.handle("add_manual_task", () => 3);
    await mount();
    const feeds = () => bridge.calls.filter((c) => c.cmd === "get_feed").length;
    const before = feeds();
    fireEvent.change(screen.getByLabelText("Task"), { target: { value: "Standup" } });
    fireEvent.change(screen.getByLabelText("Minutes"), { target: { value: "15" } });
    fireEvent.click(screen.getByRole("button", { name: "Add task" }));
    await flush();
    expect(feeds()).toBe(before + 1);
  });

  it("shows only the session card until the overview arrives", async () => {
    mockWidth(1440);
    bridge.handle("get_status", () => sessionView());
    bridge.handle("get_day_overview", () => new Promise(() => {}));
    const { container } = render(
      <NavProvider>
        <NoticeHost>
          <LiveWorkspace />
        </NoticeHost>
      </NavProvider>,
    );
    await flush();
    expect(container.querySelector("[data-mode]")).toBeNull();
    expect(screen.getByRole("button", { name: "Start recording" })).toBeInTheDocument();
  });

  it("first overview failing still renders the workspace with the offline card", async () => {
    mockWidth(1440);
    bridge.handle("get_status", () => sessionView());
    bridge.handle("get_day_overview", () => Promise.reject({ code: "store", message: "x" }));
    bridge.handle("get_feed", () => ({ rows: [], hasEarlier: false, cursor: null }));
    bridge.handle("get_failed_batches", () => []);
    const { container } = render(
      <NavProvider>
        <NoticeHost>
          <LiveWorkspace />
        </NoticeHost>
      </NavProvider>,
    );
    await flush();
    expect(container.querySelector("[data-mode]")).toHaveAttribute("data-mode", "recording");
    expect(screen.getByRole("button", { name: "Add task" })).toBeEnabled();
  });

  it("a subscribe that never settles does not hold the first load", async () => {
    mockWidth(1440);
    const bridgeModule = await import("../ipc/bridge");
    const impl = vi.mocked(bridgeModule.subscribe).getMockImplementation();
    vi.mocked(bridgeModule.subscribe).mockImplementation(((event: string, h: never) =>
      event === "summary" ? new Promise(() => {}) : impl?.(event, h)) as never);
    const { container } = await mount();
    expect(container.querySelector("[data-mode]")).not.toBeNull();
  });
});
