import { afterEach, describe, expect, it, vi } from "vitest";
import { FakeBrowser, workStore } from "./testing/fake-browser";

const g = globalThis as { browser?: unknown; chrome?: unknown };

afterEach(() => {
  delete g.browser;
  delete g.chrome;
  vi.useRealTimers();
});

describe.each(["browser", "chrome"] as const)("the background script through globalThis.%s", (ns) => {
  it("reports the focused work tab", async () => {
    vi.useFakeTimers({ now: 5_000 });
    const fake = new FakeBrowser();
    fake.store = workStore();
    fake.addWindow({ id: 1 });
    fake.addTab({ id: 11, windowId: 1, active: true, url: "https://a.test/", title: "A" });
    g[ns] = fake;
    vi.resetModules();
    const { agent } = await import("./background");
    fake.focusWindow(1);
    await vi.advanceTimersByTimeAsync(0);
    await agent.settled();
    expect(fake.port.posted).toMatchObject([
      { type: "hello", profile: "Work" },
      { type: "focus", url: "https://a.test/", title: "A", ts: 5_000 },
    ]);
  });
});
