import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { HiddenApps } from "./HiddenApps";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const calls = (cmd: string) => bridge.calls.filter((c) => c.cmd === cmd);
const NOTE = "Hiding applies from now on; reports already summarised keep their tasks.";

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
});
afterEach(() => bridge.reset());

const app = (wmClass: string, label: string) => ({ wmClass, label });

async function mount(apps: { wmClass: string; label: string }[] | null, onChanged = vi.fn()) {
  const out = render(
    <NoticeHost>
      <HiddenApps apps={apps} onChanged={onChanged} />
    </NoticeHost>,
  );
  await flush();
  return { ...out, onChanged };
}

describe("HiddenApps", () => {
  it("hidden apps empty, list, unhide, extension unavailable", async () => {
    const empty = await mount([]);
    expect(screen.getByText("Nothing hidden yet")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Choose window to hide" })).toBeInTheDocument();
    expect(screen.getByText(NOTE)).toBeInTheDocument();
    empty.unmount();

    bridge.handle("unhide_app", () => [app("org.gnome.Nautilus", "Nautilus")]);
    const listed = await mount([app("org.gnome.Nautilus", "Nautilus"), app("code", "Code")]);
    const items = screen.getAllByRole("listitem");
    expect(items.map((li) => li.textContent)).toEqual(["NautilusUnhide", "CodeUnhide"]);
    expect(screen.queryByText("Nothing hidden yet")).toBeNull();
    expect(screen.getByRole("button", { name: "Choose window to hide" })).toBeInTheDocument();
    fireEvent.click(within(items[1]!).getByRole("button", { name: "Unhide Code" }));
    await flush();
    expect(calls("unhide_app")).toEqual([{ cmd: "unhide_app", args: { wmClass: "code" } }]);
    expect(listed.onChanged).toHaveBeenCalled();
    listed.unmount();

    await mount(null);
    expect(screen.getByText("Picking a window is not available on macOS yet.")).toBeInTheDocument();
    expect(screen.queryByRole("list")).toBeNull();
    expect(screen.queryByRole("button", { name: "Choose window to hide" })).toBeNull();
  });

  it("picker toast names the app", async () => {
    bridge.handle("pick_window_to_hide", () => "Code");
    const { onChanged } = await mount([]);
    fireEvent.click(screen.getByRole("button", { name: "Choose window to hide" }));
    await flush();
    expect(calls("pick_window_to_hide")).toHaveLength(1);
    expect(screen.getByText("Code hidden")).toBeInTheDocument();
    expect(onChanged).toHaveBeenCalled();
  });

  it("no pick: no toast, nothing reloaded", async () => {
    bridge.handle("pick_window_to_hide", () => null);
    const { onChanged } = await mount([]);
    fireEvent.click(screen.getByRole("button", { name: "Choose window to hide" }));
    await flush();
    expect(screen.queryByText(/hidden$/)).toBeNull();
    expect(onChanged).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Choose window to hide" })).toBeEnabled();
  });
});
