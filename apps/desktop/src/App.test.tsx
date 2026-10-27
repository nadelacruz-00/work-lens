import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { installBridgeMock, type BridgeMock } from "./test/bridge-mock";

vi.mock("./ipc/bridge");

let bridge: BridgeMock;
beforeEach(() => {
  bridge = installBridgeMock();
  bridge.handle("get_notices", () => ({ seq: 0, active: [] }));
  bridge.handle("get_status", () => ({ rev: 1, phase: "idle" }));
  bridge.handle("get_pairing_state", () => ({ version: 1, pending: [], approved: [], ignored: [] }));
});
afterEach(() => bridge.reset());

describe("App", () => {
  it("opens on the Live Workspace view with one main heading", async () => {
    render(<App />);
    await act(async () => {});
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Live Workspace");
  });
});
