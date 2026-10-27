import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HelperStatus, PairingState } from "../ipc/types";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { helperStatus, pairingState, profile } from "../test/privacy-fixture";
import { HelperStrip } from "./HelperStrip";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
});
afterEach(() => bridge.reset());

async function mount(helper: HelperStatus | null | undefined, pairing: PairingState, onHelper = vi.fn()) {
  render(
    <NoticeHost>
      <HelperStrip helper={helper} pairing={pairing} onHelper={onHelper} />
    </NoticeHost>,
  );
  await flush();
  return onHelper;
}

describe("HelperStrip", () => {
  it("strip states (not installed, not connected, connected, pairing failed)", async () => {
    const { unmount } = render(
      <NoticeHost>
        <HelperStrip helper={null} pairing={pairingState()} onHelper={() => {}} />
      </NoticeHost>,
    );
    await flush();
    expect(screen.getByText("Browser helper not installed")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Install helper" })).toBeInTheDocument();
    unmount();

    // Every browser missing is not installed either.
    const missing = render(
      <NoticeHost>
        <HelperStrip helper={helperStatus(["missing", "missing"])} pairing={pairingState()} onHelper={() => {}} />
      </NoticeHost>,
    );
    await flush();
    expect(screen.getByText("Browser helper not installed")).toBeInTheDocument();
    missing.unmount();

    const notConnected = render(
      <NoticeHost>
        <HelperStrip helper={helperStatus(["installed", "missing"])} pairing={pairingState()} onHelper={() => {}} />
      </NoticeHost>,
    );
    await flush();
    expect(screen.getByText("Helper not connected")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Install helper" })).toBeInTheDocument();
    notConnected.unmount();

    const connected = render(
      <NoticeHost>
        <HelperStrip
          helper={helperStatus()}
          pairing={pairingState({ connectedBrowsers: ["chrome", "firefox"] })}
          onHelper={() => {}}
        />
      </NoticeHost>,
    );
    await flush();
    expect(screen.getByText("Helper connected · chrome, firefox")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Install helper" })).toBeNull();
    connected.unmount();

    await mount(helperStatus(), pairingState({ connectedBrowsers: ["firefox"], wrongBrowser: ["Work"] }));
    expect(screen.getByText("Pairing failed")).toBeInTheDocument();
    expect(
      screen.getByText("Open the WorkLens extension's options and choose Reset pairing"),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Re-pair/ })).toBeNull();
  });

  it("Install helper runs the installer and hands back the status", async () => {
    const installed = helperStatus();
    bridge.handle("install_browser_helper", () => installed);
    const onHelper = await mount(null, pairingState());
    fireEvent.click(screen.getByRole("button", { name: "Install helper" }));
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "install_browser_helper")).toHaveLength(1);
    expect(onHelper).toHaveBeenCalledWith(installed);
  });

  it("shows the pending-profile badge", async () => {
    await mount(helperStatus(), pairingState({ connectedBrowsers: ["firefox"], pending: [profile(), profile({ id: 2 })] }));
    expect(screen.getByRole("img", { name: "2 pending" })).toBeInTheDocument();
  });

  it("is neutral while the helper status loads", async () => {
    await mount(undefined, pairingState());
    expect(screen.getByText("Checking the browser helper\u2026")).toBeInTheDocument();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("an outdated browser offers Update helper", async () => {
    bridge.handle("install_browser_helper", () => helperStatus());
    await mount(helperStatus(["installed", "outdated"]), pairingState({ connectedBrowsers: ["firefox"] }));
    expect(screen.getByText("Helper connected \u00b7 firefox")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Update helper" }));
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "install_browser_helper")).toHaveLength(1);
  });
});
