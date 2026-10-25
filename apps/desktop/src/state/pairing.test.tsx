import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { call, subscribe } from "../ipc/bridge";
import type { PairingState } from "../ipc/types";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { usePairingState } from "./pairing";

vi.mock("../ipc/bridge");

function state(version: number, pending: string[] = []): PairingState {
  return {
    version,
    pending: pending.map((name, i) => ({
      id: i + 1,
      browser: "firefox",
      name,
      firstSeenMs: 0,
      supersedes: null,
      supported: true,
    })),
    approved: [],
    ignored: [],
    connectedBrowsers: [],
    wrongBrowser: [],
  };
}

function deferred<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

let mock: BridgeMock;

beforeEach(() => {
  mock = installBridgeMock();
  mock.reset();
});

describe("usePairingState", () => {
  it("subscribes to pairing before it snapshots", async () => {
    const listening = deferred<() => void>();
    vi.mocked(subscribe).mockImplementationOnce(() => listening.promise);
    mock.handle("get_pairing_state", () => state(1));
    const { result } = renderHook(() => usePairingState());
    await act(async () => {});
    expect(mock.calls).toEqual([]);
    expect(vi.mocked(subscribe)).toHaveBeenCalledWith("pairing", expect.any(Function));
    await act(async () => listening.resolve(() => {}));
    await waitFor(() => expect(result.current?.version).toBe(1));
    expect(mock.calls.map((c) => c.cmd)).toEqual(["get_pairing_state"]);
    expect(vi.mocked(subscribe).mock.invocationCallOrder[0]).toBeLessThan(
      vi.mocked(call).mock.invocationCallOrder[0] ?? 0,
    );
  });

  it("a newer event beats an older snapshot", async () => {
    const snapshot = deferred<PairingState>();
    mock.handle("get_pairing_state", () => snapshot.promise);
    const { result } = renderHook(() => usePairingState());
    await waitFor(() => expect(mock.calls.map((c) => c.cmd)).toEqual(["get_pairing_state"]));
    act(() => mock.emit("pairing", state(5, ["Work"])));
    await act(async () => snapshot.resolve(state(3)));
    expect(result.current).toEqual(state(5, ["Work"]));
  });

  it("a newer snapshot beats an older event", async () => {
    const snapshot = deferred<PairingState>();
    mock.handle("get_pairing_state", () => snapshot.promise);
    const { result } = renderHook(() => usePairingState());
    await waitFor(() => expect(mock.calls.map((c) => c.cmd)).toEqual(["get_pairing_state"]));
    act(() => mock.emit("pairing", state(2, ["Old"])));
    await act(async () => snapshot.resolve(state(4, ["Work"])));
    expect(result.current).toEqual(state(4, ["Work"]));
    act(() => mock.emit("pairing", state(3, ["Stale"])));
    expect(result.current).toEqual(state(4, ["Work"]));
  });
});
