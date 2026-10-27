import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { call, subscribe } from "../ipc/bridge";
import type { SessionView } from "../ipc/types";
import { installBridgeMock, type BridgeMock } from "../test/bridge-mock";
import { useSessionView } from "./session";

vi.mock("../ipc/bridge");

function view(rev: number, phase: SessionView["phase"] = "idle"): SessionView {
  return {
    rev,
    phase,
    sessionId: null,
    startedAtMs: null,
    pausedUntilMs: null,
    away: null,
    capturePaused: [],
    degraded: false,
    linking: false,
  };
}

/** A promise the test resolves. */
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

describe("useSessionView", () => {
  it("useSessionView subscribes before it snapshots", async () => {
    const listening = deferred<() => void>();
    vi.mocked(subscribe).mockImplementationOnce(() => listening.promise);
    mock.handle("get_status", () => view(1));
    const { result } = renderHook(() => useSessionView());
    await act(async () => {});
    expect(mock.calls).toEqual([]);
    expect(vi.mocked(subscribe)).toHaveBeenCalledWith("session", expect.any(Function));
    await act(async () => listening.resolve(() => {}));
    await waitFor(() => expect(result.current?.rev).toBe(1));
    expect(mock.calls.map((c) => c.cmd)).toEqual(["get_status"]);
    expect(vi.mocked(subscribe).mock.invocationCallOrder[0]).toBeLessThan(
      vi.mocked(call).mock.invocationCallOrder[0] ?? 0,
    );
  });

  it("a newer event beats an older snapshot", async () => {
    const snapshot = deferred<SessionView>();
    mock.handle("get_status", () => snapshot.promise);
    const { result } = renderHook(() => useSessionView());
    await waitFor(() => expect(mock.calls.map((c) => c.cmd)).toEqual(["get_status"]));
    act(() => mock.emit("session", view(5, "recording")));
    await act(async () => snapshot.resolve(view(3, "idle")));
    expect(result.current).toEqual(view(5, "recording"));
  });

  it("a newer snapshot beats an older event", async () => {
    const snapshot = deferred<SessionView>();
    mock.handle("get_status", () => snapshot.promise);
    const { result } = renderHook(() => useSessionView());
    await waitFor(() => expect(mock.calls.map((c) => c.cmd)).toEqual(["get_status"]));
    act(() => mock.emit("session", view(2, "paused")));
    await act(async () => snapshot.resolve(view(4, "recording")));
    expect(result.current).toEqual(view(4, "recording"));
    act(() => mock.emit("session", view(3, "idle")));
    expect(result.current).toEqual(view(4, "recording"));
    act(() => mock.emit("session", view(6, "idle")));
    expect(result.current).toEqual(view(6, "idle"));
  });
});
