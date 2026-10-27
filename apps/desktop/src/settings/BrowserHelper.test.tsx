import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NoticeHost } from "../notices/NoticeHost";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { BrowserHelper } from "./BrowserHelper";

vi.mock("../ipc/bridge");

let bridge: BridgeMock;
const flush = () => act(async () => {});

beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
});
afterEach(() => bridge.reset());

const mount = async () => {
  render(
    <NoticeHost>
      <BrowserHelper />
    </NoticeHost>,
  );
  await flush();
};

describe("BrowserHelper settings", () => {
  it("browser rows show Install and Reinstall (helper outdated)", async () => {
    bridge.handle("get_helper_status", () => ({
      appVersion: "0.1.0",
      hostVersion: "0.1.0",
      browsers: [
        { family: "chromium", state: "installed" },
        { family: "firefox", state: "missing" },
        { family: "brave", state: "outdated", reason: "manifest" },
      ],
    }));
    bridge.handle("install_browser_helper", () => ({
      appVersion: "0.1.0",
      hostVersion: "0.1.0",
      browsers: [{ family: "firefox", state: "installed" }],
    }));
    await mount();
    expect(screen.getByText("Chromium")).toBeInTheDocument();
    expect(screen.getByText("Firefox")).toBeInTheDocument();
    expect(screen.getByText("Brave")).toBeInTheDocument();
    expect(screen.getAllByRole("button")).toHaveLength(2);
    expect(screen.getByRole("button", { name: "Reinstall (helper outdated)" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Install" }));
    await flush();
    expect(bridge.calls.filter((c) => c.cmd === "install_browser_helper")).toHaveLength(1);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("says when no browser is found", async () => {
    bridge.handle("get_helper_status", () => ({ appVersion: "0.1.0", hostVersion: null, browsers: [] }));
    await mount();
    expect(screen.getByText("No supported browser found.")).toBeInTheDocument();
  });
});
