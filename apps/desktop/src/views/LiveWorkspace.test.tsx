import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NavProvider } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { mockWidth, sessionView } from "../test/session-fixture";
import { LiveWorkspace } from "./LiveWorkspace";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});

async function mount(hasDraft = false, view = sessionView()) {
  bridge.handle("get_status", () => view);
  bridge.handle("get_day_overview", () => ({ today: "2025-10-24", hasDraft, yesterday: null }));
  bridge.handle("get_feed", () => ({ rows: [], hasEarlier: false, cursor: null }));
  bridge.handle("get_failed_batches", () => []);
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
  });
});
