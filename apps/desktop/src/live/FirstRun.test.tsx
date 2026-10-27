import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PairingState, SetupState } from "../ipc/types";
import { NavProvider, useNav } from "../layout/nav";
import { NoticeHost } from "../notices/NoticeHost";
import { ShowSetupChecklist } from "../settings/ShowSetupChecklist";
import { hideSetupChecklist } from "../state/setupChecklist";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { pairingState, profile } from "../test/privacy-fixture";
import { mockWidth, sessionView } from "../test/session-fixture";
import { SetupSessionCard } from "./SetupSessionCard";
import { StartNotes } from "./StartNotes";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});
const calls = (cmd: string) => bridge.calls.filter((c) => c.cmd === cmd);

const browser = (over = {}) => ({ family: "firefox", manifestInstalled: true, hostConnected: false, requested: false, ...over });
const setupState = (over: Partial<SetupState> = {}): SetupState => ({
  hasKey: true,
  keyVerified: false,
  extension: "missing",
  helper: { appVersion: "0.1.0", hostVersion: "0.1.0", browsers: [{ family: "firefox", state: "installed" }] },
  browsers: [browser()],
  approvedCount: 0,
  ...over,
});
const green = () =>
  setupState({ keyVerified: true, extension: "connected", browsers: [browser({ hostConnected: true, requested: true })], approvedCount: 1 });

function Probe() {
  return <span data-testid="view">{useNav().view}</span>;
}

async function mount(setup: SetupState, pairing: PairingState = pairingState(), extra: React.ReactNode = null) {
  bridge.handle("get_setup", () => setup);
  bridge.handle("get_pairing_state", () => pairing);
  bridge.handle("get_status", () => sessionView());
  bridge.handle("get_openrouter", () => ({ hasKey: setup.hasKey, keyVerified: setup.keyVerified, model: "m", fallbackModels: [] }));
  render(
    <NavProvider>
      <NoticeHost>
        <SetupSessionCard />
        <Probe />
        {extra}
      </NoticeHost>
    </NavProvider>,
  );
  await flush();
}


beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  mockWidth(1440);
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(() => {
  bridge.reset();
  hideSetupChecklist();
  vi.useRealTimers();
});

describe("FirstRun", () => {
  it("no browser shows three steps", async () => {
    await mount(setupState({ browsers: [], helper: { appVersion: "0.1.0", hostVersion: null, browsers: [] } }));
    const items = within(screen.getByRole("list", { name: "Set up WorkLens" })).getAllByRole("listitem");
    expect(items).toHaveLength(3);
    expect(screen.queryByText("Approve it here")).toBeNull();
    expect(screen.queryByText(/Name your work profile/)).toBeNull();
  });

  it("browser without an approved profile warns on Start and Approve now jumps", async () => {
    await mount(setupState({ keyVerified: true }), pairingState({ pending: [profile()] }));
    expect(screen.getByRole("button", { name: "Start recording" })).toBeEnabled();
    expect(screen.getByText("Browser windows won't be captured until a profile is approved")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Approve now" }));
    expect(Element.prototype.scrollIntoView).toHaveBeenCalled();
    expect(screen.getByTestId("view")).toHaveTextContent("live");
  });

  it("Approve now goes to Privacy when the checklist is closed", () => {
    render(
      <NavProvider>
        <StartNotes setup={{ setup: setupState(), steps: null, pairing: null, onPairing: () => {}, reload: () => {}, open: false }} />
        <Probe />
      </NavProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Approve now" }));
    expect(screen.getByTestId("view")).toHaveTextContent("privacy");
  });

  it("all green collapses to Setup complete and Settings re-opens it", async () => {
    await mount(green(), pairingState(), <ShowSetupChecklist />);
    expect(screen.getByText("Setup complete")).toBeInTheDocument();
    expect(screen.queryByRole("list", { name: "Set up WorkLens" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show setup checklist" }));
    await flush();
    expect(screen.getByRole("list", { name: "Set up WorkLens" })).toBeInTheDocument();
    expect(screen.getByTestId("view")).toHaveTextContent("live");
  });

  it("step 2 polls every 5 s only while red", async () => {
    vi.useFakeTimers();
    let state = setupState();
    await mount(state);
    const quick = () => calls("get_setup").filter((c) => (c.args as { includeHelper: boolean }).includeHelper === false).length;
    expect(quick()).toBe(0);
    await act(async () => void (await vi.advanceTimersByTimeAsync(5000)));
    expect(quick()).toBe(1);
    await act(async () => void (await vi.advanceTimersByTimeAsync(10_000)));
    expect(quick()).toBe(3);
    state = setupState({ extension: "connected" });
    bridge.handle("get_setup", () => state);
    await act(async () => void (await vi.advanceTimersByTimeAsync(5000)));
    expect(quick()).toBe(4);
    await act(async () => void (await vi.advanceTimersByTimeAsync(30_000)));
    expect(quick()).toBe(4);
  });

  it("step 4 turns green when the host connects and a request arrives", async () => {
    await mount(setupState());
    const row = () => screen.getByTestId("step-profile-firefox");
    expect(row()).toHaveAttribute("data-done", "false");
    expect(row()).toHaveTextContent("Open the WorkLens extension's options in Firefox");
    bridge.handle("get_setup", () => setupState({ browsers: [browser({ hostConnected: true, requested: true })] }));
    await act(async () => bridge.emit("pairing", pairingState({ version: 2, pending: [profile()], connectedBrowsers: ["firefox"] })));
    await flush();
    expect(row()).toHaveAttribute("data-done", "true");
  });

  it("subscribe-then-snapshot converge for the inline pairing rows", async () => {
    // Event first, an older snapshot after.
    let release!: (s: PairingState) => void;
    const snapshot = new Promise<PairingState>((r) => (release = r));
    bridge.handle("get_setup", () => setupState());
    bridge.handle("get_pairing_state", () => snapshot);
    bridge.handle("get_status", () => sessionView());
    bridge.handle("get_openrouter", () => ({ hasKey: true, keyVerified: false, model: "m", fallbackModels: [] }));
    const { unmount } = render(
      <NavProvider>
        <NoticeHost>
          <SetupSessionCard />
        </NoticeHost>
      </NavProvider>,
    );
    await flush();
    await act(async () => bridge.emit("pairing", pairingState({ version: 5, pending: [profile({ name: "Event" })] })));
    await act(async () => release(pairingState({ version: 3, pending: [profile({ name: "Old" })] })));
    expect(screen.getByRole("button", { name: "Approve Event" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve Old" })).toBeNull();
    unmount();

    // Snapshot first, a newer event after.
    bridge.handle("get_pairing_state", () => pairingState({ version: 1, pending: [profile({ name: "Snap" })] }));
    render(
      <NavProvider>
        <NoticeHost>
          <SetupSessionCard />
        </NoticeHost>
      </NavProvider>,
    );
    await flush();
    expect(screen.getByRole("button", { name: "Approve Snap" })).toBeInTheDocument();
    await act(async () => bridge.emit("pairing", pairingState({ version: 2, pending: [profile({ name: "Later" })] })));
    expect(screen.getByRole("button", { name: "Approve Later" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve Snap" })).toBeNull();
  });

  it("no key line on Start", async () => {
    await mount(setupState({ keyVerified: false, browsers: [], helper: { appVersion: "0.1.0", hostVersion: null, browsers: [] } }));
    expect(screen.getByText("No API key: capture paused until one works")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Start recording" })).toBeEnabled();
  });

  it("the key and extension steps act", async () => {
    await mount(setupState());
    bridge.handle("open_link", () => undefined);
    fireEvent.click(screen.getByRole("button", { name: "Download zip" }));
    await flush();
    expect(calls("open_link")[0]?.args).toEqual({ id: "extension_release" });
    fireEvent.click(screen.getByRole("button", { name: "Add key" }));
    expect(screen.getByTestId("view")).toBeInTheDocument();
  });
});
