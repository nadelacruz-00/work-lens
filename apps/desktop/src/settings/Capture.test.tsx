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
const DEFAULTS: Record<string, number> = { "Frame scale": 60, "JPEG quality": 70, "Capture every": 60, "Idle after": 5 };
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
      fireEvent.change(screen.getByLabelText(label), { target: { value: String(DEFAULTS[label]) } });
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

  it("a failed idle write says the other settings were saved", async () => {
    await mount();
    bridge.handle("set_capture_settings", () => {
      throw { code: "platform", message: "The desktop didn't answer. Try again." };
    });
    fireEvent.change(screen.getByLabelText("Idle after"), { target: { value: "9" } });
    await save();
    expect(screen.getByText("Saved, but the idle threshold didn't reach the GNOME extension")).toBeInTheDocument();
    expect(screen.queryByText("Saved")).toBeNull();
  });

  it("a failed read shows an inline error and Retry reads again", async () => {
    bridge.handle("get_capture_settings", () => {
      throw { code: "internal", message: "x" };
    });
    render(
      <NoticeHost>
        <Capture />
      </NoticeHost>,
    );
    await flush();
    expect(screen.getByText("Couldn't read the capture settings.")).toBeInTheDocument();
    bridge.handle("get_capture_settings", () => settings());
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await flush();
    expect(screen.getByLabelText("Frame scale")).toHaveValue("60");
  });
});
