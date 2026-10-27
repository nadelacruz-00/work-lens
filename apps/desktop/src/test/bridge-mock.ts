// A stand-in for src/ipc/bridge.ts. Use with `vi.mock("../ipc/bridge")`
// (the path from the test file), then `installBridgeMock()`.
import { vi } from "vitest";
import { call, subscribe } from "../ipc/bridge";

export interface BridgeMock {
  /** Answers `cmd` with `fn(args)` (a value or a promise). */
  handle(cmd: string, fn: (args?: any) => unknown): void;
  /** Delivers `payload` to every subscriber of `event`. */
  emit(event: string, payload: unknown): void;
  /** Every `call`, in order. */
  calls: { cmd: string; args?: unknown }[];
  reset(): void;
}

export function installBridgeMock(): BridgeMock {
  const handlers = new Map<string, (args?: any) => unknown>();
  const listeners = new Map<string, Set<(payload: unknown) => void>>();
  const calls: { cmd: string; args?: unknown }[] = [];

  vi.mocked(call).mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push(args === undefined ? { cmd } : { cmd, args });
    const fn = handlers.get(cmd);
    if (!fn) throw { code: "internal", message: `no mock for ${cmd}` };
    return (await fn(args)) as never;
  });
  vi.mocked(subscribe).mockImplementation(async (event: string, handler: (p: never) => void) => {
    const set = listeners.get(event) ?? new Set();
    listeners.set(event, set);
    const h = handler as (payload: unknown) => void;
    set.add(h);
    return () => {
      set.delete(h);
    };
  });

  return {
    handle(cmd, fn) {
      handlers.set(cmd, fn);
    },
    emit(event, payload) {
      for (const h of [...(listeners.get(event) ?? [])]) h(payload);
    },
    calls,
    reset() {
      handlers.clear();
      listeners.clear();
      calls.length = 0;
      vi.mocked(call).mockClear();
      vi.mocked(subscribe).mockClear();
    },
  };
}
