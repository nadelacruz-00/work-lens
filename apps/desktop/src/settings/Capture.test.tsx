import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import type { CaptureSettingsView } from "../ipc/types";
import { Capture } from "./Capture";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const settings = (over: Partial<CaptureSettingsView> = {}): CaptureSettingsView => ({
  scale: 60,
  quality: 70,
  periodS: 60,
  idleMinutes: 5,
  ...over,
});

async function mount(v = settings()) {
  bridge.handle("get_capture_settings", () => v);
  render(
    <NoticeHost>
      <Capture />
    </NoticeHost>,
  );
  await flush();
}
const save = async () => {
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await flush();
};
const saves = () => bridge.calls.filter((c) => c.cmd === "set_capture_settings");

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
});
afterEach(() => bridge.reset());

describe("Capture settings", () => {
  it("capture inline errors at the bounds", async () => {
    await mount();
    const cases: [string, string, string, string][] = [
      ["Frame scale", "9", "101", "10 to 100 percent"],
      ["JPEG quality", "29", "96", "30 to 95"],
      ["Capture every", "29", "301", "30 to 300 seconds"],
      ["Idle after", "0", "31", "1 to 30 minutes"],
    ];
    for (const [label, low, high, msg] of cases) {
      for (const bad of [low, high]) {
        fireEvent.change(screen.getByLabelText(label), { target: { value: bad } });
        await save();
        expect(screen.getByText(msg)).toBeInTheDocument();
      }
      fireEvent.change(screen.getByLabelText(label), { target: { value: label === "Idle after" ? "5" : label === "JPEG quality" ? "70" : label === "Frame scale" ? "60" : "60" } });
    }
    expect(saves()).toHaveLength(0);
    bridge.handle("set_capture_settings", (a: { v: CaptureSettingsView }) => a.v);
    fireEvent.change(screen.getByLabelText("Frame scale"), { target: { value: "10" } });
    fireEvent.change(screen.getByLabelText("Capture every"), { target: { value: "300" } });
    await save();
    expect(saves()[0]?.args).toEqual({ v: { scale: 10, quality: 70, periodS: 300, idleMinutes: 5 } });
    expect(screen.getByText("Saved")).toBeInTheDocument();
  });

  it("idle field disabled without the extension", async () => {
    await mount(settings({ idleMinutes: null }));
    expect(screen.getByLabelText("Idle after")).toBeDisabled();
    expect(screen.getByText("Needs the WorkLens GNOME extension.")).toBeInTheDocument();
    bridge.handle("set_capture_settings", (a: { v: CaptureSettingsView }) => ({ ...a.v, idleMinutes: null }));
    await save();
    expect(saves()[0]?.args).toEqual({ v: { scale: 60, quality: 70, periodS: 60, idleMinutes: null } });
  });
});
