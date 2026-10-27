import type { SessionView } from "../ipc/types";

export const sessionView = (over: Partial<SessionView> = {}): SessionView => ({
  rev: 1,
  phase: "idle",
  sessionId: null,
  startedAtMs: null,
  pausedUntilMs: null,
  away: null,
  capturePaused: [],
  degraded: false,
  linking: false,
  ...over,
});

/** A `matchMedia` that matches the `max-width` queries wider than `width`. */
export function mockWidth(width: number) {
  window.matchMedia = ((query: string) => {
    const max = /max-width:\s*(\d+)px/.exec(query);
    return {
      matches: max ? width <= Number(max[1]) : false,
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    };
  }) as unknown as typeof window.matchMedia;
}
