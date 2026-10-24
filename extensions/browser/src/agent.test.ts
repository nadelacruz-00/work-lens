import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import extBlur from "../fixtures/ext-blur.json";
import extFocus from "../fixtures/ext-focus.json";
import extHello from "../fixtures/ext-hello.json";
import hostHello from "../fixtures/host-hello.json";
import hostResync from "../fixtures/host-resync.json";
import protocolFile from "../protocol.json";
import { createAgent, HOST_NAME, type Agent } from "./agent";
import { FakeBrowser, HOST_HELLO, WORK_TOKEN, workStore } from "./testing/fake-browser";

const T0 = 1_760_000_000_000;

let fake: FakeBrowser;
let agent: Agent;
let logs: unknown[][];

/** Lets queued event handling (promises and 0 ms timers) run. */
async function settle(): Promise<void> {
  await vi.advanceTimersByTimeAsync(0);
  await agent.settled();
}

function start(store: Record<string, unknown> = workStore()): void {
  fake.store = store;
  logs = [];
  const log = (...args: unknown[]) => logs.push(args);
  agent = createAgent(fake, { log: { warn: log } });
}

/** One focused normal window (1) with an active work tab (11) and a background tab (12). */
function oneWindow(): void {
  fake.addWindow({ id: 1, focused: false });
  fake.addTab({ id: 11, windowId: 1, active: true, url: "https://jira.test/browse/W-1?q=secret", title: "W-1 Jira" });
  fake.addTab({ id: 12, windowId: 1, active: false, url: "https://news.test/", title: "News" });
}

beforeEach(() => {
  vi.useFakeTimers({ now: T0 });
  fake = new FakeBrowser();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("an unnamed or non-work profile", () => {
  it.each([
    ["nothing stored", {}],
    ["a name but not marked work", { profile: "Work", work: false, token: WORK_TOKEN }],
    ["marked work but no name", { profile: "  ", work: true, token: WORK_TOKEN }],
    ["marked work with a name but no token", { profile: "Work", work: true }],
  ])("sends nothing and opens no native port: %s", async (_label, store) => {
    oneWindow();
    start(store);
    fake.runtime.onStartup.fire();
    await settle();
    fake.focusWindow(1);
    fake.tabs.onActivated.fire({ tabId: 12, windowId: 1 });
    fake.focusWindow(FakeBrowser.WINDOW_ID_NONE);
    await settle();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(fake.connectCalls).toEqual([]);
    expect(fake.sent).toEqual([]);
  });
});

describe("a work profile", () => {
  it("connects to the WorkLens host and says hello with profile, token and version", async () => {
    oneWindow();
    start();
    await settle();
    expect(fake.connectCalls).toEqual([HOST_NAME]);
    expect(HOST_NAME).toBe("com.nadelacruz.worklens");
    expect(fake.port.posted).toEqual([
      { type: "hello", profile: "Work", token: WORK_TOKEN, extVersion: "0.1.0" },
    ]);
  });

  it("sends one focus message with the active tab's url and title when a window gains focus", async () => {
    oneWindow();
    start();
    await settle();
    vi.setSystemTime(T0 + 500);
    fake.focusWindow(1);
    await settle();
    expect(fake.events).toEqual([
      {
        type: "focus",
        profile: "Work",
        token: WORK_TOKEN,
        url: "https://jira.test/browse/W-1?q=secret",
        title: "W-1 Jira",
        ts: T0 + 500,
      },
    ]);
  });

  it("sends blur when focus leaves the browser (WINDOW_ID_NONE)", async () => {
    oneWindow();
    start();
    await settle();
    vi.setSystemTime(T0 + 900);
    fake.focusWindow(FakeBrowser.WINDOW_ID_NONE);
    await settle();
    expect(fake.events).toEqual([{ type: "blur", profile: "Work", token: WORK_TOKEN, ts: T0 + 900 }]);
  });

  it("sends focus when the user switches tabs in the focused window", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    start();
    await settle();
    fake.tabList[0]!.active = false;
    fake.tabList[1]!.active = true;
    fake.tabs.onActivated.fire({ tabId: 12, windowId: 1 });
    await settle();
    expect(fake.events).toMatchObject([{ type: "focus", url: "https://news.test/", title: "News" }]);
  });

  it("sends focus when the active tab of the focused window changes url or title", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    start();
    await settle();
    const tab = fake.tabList[0]!;
    tab.title = "W-2 Jira";
    fake.tabs.onUpdated.fire(11, { title: "W-2 Jira" }, { ...tab });
    tab.url = "https://jira.test/browse/W-3";
    fake.tabs.onUpdated.fire(11, { url: tab.url }, { ...tab });
    fake.tabs.onUpdated.fire(11, { status: "complete" } as never, { ...tab });
    await settle();
    expect(fake.events).toMatchObject([
      { type: "focus", title: "W-2 Jira" },
      { type: "focus", url: "https://jira.test/browse/W-3" },
    ]);
  });

  it("sends nothing when a background tab updates", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    start();
    await settle();
    const bg = fake.tabList[1]!;
    fake.tabs.onUpdated.fire(12, { title: "News (1)" }, { ...bg, title: "News (1)" });
    await settle();
    expect(fake.events).toEqual([]);
  });

  it("sends nothing when the active tab of an unfocused window updates or activates", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    fake.addWindow({ id: 2, focused: false });
    fake.addTab({ id: 21, windowId: 2, active: true, url: "https://other.test/", title: "Other" });
    start();
    await settle();
    fake.tabs.onUpdated.fire(21, { title: "Other 2" }, { ...fake.tabList[2]!, title: "Other 2" });
    fake.tabs.onActivated.fire({ tabId: 21, windowId: 2 });
    await settle();
    expect(fake.events).toEqual([]);
  });

  it("never sends a private (incognito) tab: focusing a private window reports blur", async () => {
    oneWindow();
    fake.addWindow({ id: 3, incognito: true });
    fake.addTab({ id: 31, windowId: 3, active: true, incognito: true, url: "https://private.test/", title: "Private" });
    start();
    await settle();
    fake.focusWindow(3);
    fake.tabs.onUpdated.fire(31, { title: "Private 2" }, { ...fake.tabList[2]!, title: "Private 2" });
    await settle();
    expect(fake.events).toEqual([{ type: "blur", profile: "Work", token: WORK_TOKEN, ts: T0 }]);
    expect(JSON.stringify(fake.sent)).not.toContain("private.test");
  });

  it("keeps messages in event order even when lookups resolve out of order", async () => {
    oneWindow();
    start();
    await settle();
    const slowGet = fake.windows.get;
    fake.windows.get = async (id: number) => {
      await new Promise((r) => setTimeout(r, 50));
      return slowGet(id);
    };
    fake.focusWindow(1);
    fake.focusWindow(FakeBrowser.WINDOW_ID_NONE);
    await vi.advanceTimersByTimeAsync(100);
    await settle();
    expect(fake.events.map((m) => m.type)).toEqual(["focus", "blur"]);
  });
});

describe("the native port", () => {
  it("reconnects after a 1 s backoff when the host disconnects, and says hello again", async () => {
    oneWindow();
    start();
    await settle();
    fake.port.hostDisconnect();
    await vi.advanceTimersByTimeAsync(999);
    expect(fake.connectCalls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    await settle();
    expect(fake.connectCalls).toHaveLength(2);
    expect(fake.port.posted).toEqual([
      { type: "hello", profile: "Work", token: WORK_TOKEN, extVersion: "0.1.0" },
    ]);
  });

  it("doubles the backoff on each failed attempt up to 30 s, and resets after the host's hello", async () => {
    fake.autoReply = false;
    start();
    await settle();
    const delays: number[] = [];
    for (let i = 0; i < 7; i++) {
      const before = fake.connectCalls.length;
      fake.port.hostDisconnect("Specified native messaging host not found.");
      let waited = 0;
      while (fake.connectCalls.length === before) {
        await vi.advanceTimersByTimeAsync(100);
        waited += 100;
      }
      delays.push(waited);
    }
    expect(delays).toEqual([1000, 2000, 4000, 8000, 16000, 30000, 30000]);

    fake.port.reply(HOST_HELLO);
    fake.port.hostDisconnect();
    await vi.advanceTimersByTimeAsync(1000);
    expect(fake.connectCalls).toHaveLength(9);
  });

  it("delivers an event that arrived while disconnected after the reconnect's hello", async () => {
    oneWindow();
    start();
    await settle();
    fake.port.hostDisconnect();
    fake.focusWindow(1);
    await settle();
    await vi.advanceTimersByTimeAsync(1000);
    await settle();
    expect(fake.port.posted).toMatchObject([{ type: "hello" }, { type: "focus", url: "https://jira.test/browse/W-1?q=secret" }]);
  });

  it("connects lazily on an event after the service worker slept (no port yet)", async () => {
    oneWindow();
    // A woken service worker: start() runs, then the waking event fires at once.
    start();
    fake.focusWindow(1);
    await settle();
    expect(fake.connectCalls).toHaveLength(1);
    expect(fake.port.posted).toMatchObject([{ type: "hello" }, { type: "focus" }]);
  });

  it("connects on runtime.onStartup and onInstalled without opening a second port", async () => {
    start();
    fake.runtime.onStartup.fire();
    fake.runtime.onInstalled.fire({ reason: "update" });
    await settle();
    expect(fake.connectCalls).toHaveLength(1);
  });

  it("treats a connectNative that throws as a disconnect and retries with backoff", async () => {
    start({});
    await settle();
    let fail = true;
    const real = fake.runtime.connectNative;
    fake.runtime.connectNative = (name: string) => {
      if (fail) {
        fake.connectCalls.push(name);
        throw new Error("nativeMessaging permission missing");
      }
      return real(name);
    };
    await fake.storage.local.set(workStore());
    await settle();
    expect(fake.connectCalls).toHaveLength(1);
    fail = false;
    await vi.advanceTimersByTimeAsync(1000);
    await settle();
    expect(fake.connectCalls).toHaveLength(2);
    // No window to read: the initial report is a blur.
    expect(fake.port.posted).toMatchObject([{ type: "hello" }, { type: "blur" }]);
  });

  it("drops a host that speaks another protocol and retries later", async () => {
    fake.autoReply = false;
    start();
    await settle();
    const first = fake.port;
    first.reply({ type: "hello", hostVersion: "9.0.0", protocol: 2 });
    await settle();
    expect(first.disconnected).toBe(true);
    await vi.advanceTimersByTimeAsync(1000);
    expect(fake.connectCalls).toHaveLength(2);
    expect(logs.flat().join(" ")).toMatch(/protocol/);
  });
});

describe("the last focus state", () => {
  const FOCUS_W1 = { type: "focus", profile: "Work", token: WORK_TOKEN, url: "https://jira.test/browse/W-1?q=secret", title: "W-1 Jira", ts: T0 };
  const HELLO = { type: "hello", profile: "Work", token: WORK_TOKEN, extVersion: "0.1.0" };

  it("is not posted before the host answers hello", async () => {
    oneWindow();
    fake.autoReply = false;
    start();
    await settle();
    fake.focusWindow(1);
    await settle();
    expect(fake.port.posted).toEqual([HELLO]);
    fake.port.reply(HOST_HELLO);
    await settle();
    expect(fake.port.posted).toEqual([HELLO, FOCUS_W1]);
  });

  it("survives a reconnect whose port dies before the host answers, and reaches the next one", async () => {
    oneWindow();
    fake.autoReply = false;
    start();
    await settle();
    fake.port.reply(HOST_HELLO);
    fake.port.hostDisconnect();
    fake.focusWindow(1);
    await settle();
    await vi.advanceTimersByTimeAsync(1000);
    await settle();
    expect(fake.connectCalls).toHaveLength(2);
    fake.port.hostDisconnect("Native host has exited.");
    await vi.advanceTimersByTimeAsync(2000);
    await settle();
    expect(fake.connectCalls).toHaveLength(3);
    fake.port.reply(HOST_HELLO);
    await settle();
    expect(fake.port.posted).toEqual([HELLO, FOCUS_W1]);
  });

  it("is re-sent after every answered hello, so a restarted host learns the current state", async () => {
    oneWindow();
    start();
    await settle();
    fake.focusWindow(1);
    await settle();
    expect(fake.port.posted).toEqual([HELLO, FOCUS_W1]);
    fake.port.hostDisconnect();
    await vi.advanceTimersByTimeAsync(1000);
    await settle();
    expect(fake.connectCalls).toHaveLength(2);
    expect(fake.port.posted).toEqual([HELLO, FOCUS_W1]);
  });

  it("is re-sent under the current profile name after a rename", async () => {
    oneWindow();
    start();
    await settle();
    fake.focusWindow(1);
    await settle();
    await fake.storage.local.set({ profile: "Client A" });
    fake.port.hostDisconnect();
    await vi.advanceTimersByTimeAsync(1000);
    await settle();
    expect(fake.port.posted).toMatchObject([
      { type: "hello", profile: "Client A" },
      { type: "focus", profile: "Client A", ts: T0 },
    ]);
  });

  it("is kept when postMessage throws on a port that looked live, and delivered after reconnecting", async () => {
    oneWindow();
    start();
    await settle();
    const first = fake.port;
    first.disconnected = true; // died without onDisconnect yet: postMessage throws
    fake.focusWindow(1);
    await settle();
    await vi.advanceTimersByTimeAsync(1000);
    await settle();
    expect(fake.connectCalls).toHaveLength(2);
    expect(fake.port).not.toBe(first);
    expect(fake.port.posted).toEqual([HELLO, FOCUS_W1]);
  });
});

describe("unreadable windows and tabs", () => {
  it("reports blur when the newly focused window cannot be read (e.g. devtools)", async () => {
    oneWindow();
    start();
    await settle();
    fake.windows.onFocusChanged.fire(99);
    await settle();
    expect(fake.events).toEqual([{ type: "blur", profile: "Work", token: WORK_TOKEN, ts: T0 }]);
  });

  it("reports blur when the activated tab of the focused window cannot be read", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    start();
    await settle();
    fake.tabs.onActivated.fire({ tabId: 404, windowId: 1 });
    await settle();
    expect(fake.events).toEqual([{ type: "blur", profile: "Work", token: WORK_TOKEN, ts: T0 }]);
  });
});

describe("options changes", () => {
  it("starts sending once the profile is named and marked work, beginning with the focused tab", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    start({ token: WORK_TOKEN });
    await settle();
    expect(fake.connectCalls).toEqual([]);
    await fake.storage.local.set({ profile: "Work", work: true });
    await settle();
    expect(fake.port.posted).toMatchObject([
      { type: "hello", profile: "Work" },
      { type: "focus", profile: "Work", title: "W-1 Jira" },
    ]);
  });

  it("stops sending and closes the port when the work flag is cleared", async () => {
    oneWindow();
    start();
    await settle();
    const port = fake.port;
    await fake.storage.local.set({ work: false });
    await settle();
    expect(port.disconnected).toBe(true);
    fake.focusWindow(1);
    await settle();
    await vi.advanceTimersByTimeAsync(60_000);
    // Only the final blur posted while the port closed.
    expect(fake.events).toEqual([{ type: "blur", profile: "Work", token: WORK_TOKEN, ts: T0 }]);
    expect(fake.connectCalls).toHaveLength(1);
  });

  it("uses a renamed profile in the following messages", async () => {
    oneWindow();
    start();
    await settle();
    await fake.storage.local.set({ profile: "Client A" });
    fake.focusWindow(1);
    await settle();
    expect(fake.events).toMatchObject([{ type: "focus", profile: "Client A" }]);
  });

  it("ignores changes to other storage areas", async () => {
    start({});
    await settle();
    fake.storage.onChanged.fire({ work: { newValue: true } }, "sync");
    await settle();
    expect(fake.connectCalls).toEqual([]);
  });
});

describe("first run", () => {
  it("opens the options page on install, not on update", async () => {
    start({});
    fake.runtime.onInstalled.fire({ reason: "install" });
    fake.runtime.onInstalled.fire({ reason: "update" });
    await settle();
    expect(fake.optionsOpened).toBe(1);
  });
});

describe("logging", () => {
  it("never logs a url, a title or the token", async () => {
    oneWindow();
    start();
    await settle();
    fake.focusWindow(1);
    fake.port.hostDisconnect();
    await vi.advanceTimersByTimeAsync(1000);
    fake.port.reply({ type: "hello", hostVersion: "9", protocol: 2 });
    await settle();
    const text = JSON.stringify(logs);
    expect(logs.length).toBeGreaterThan(0);
    for (const secret of ["jira.test", "W-1 Jira", "secret", WORK_TOKEN]) {
      expect(text).not.toContain(secret);
    }
  });
});

describe("resync", () => {
  const RESYNC = { type: "resync" };

  it("answers the host's resync with the focused tab, freshly dated", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    start();
    await settle();
    fake.focusWindow(1);
    await settle();
    vi.setSystemTime(T0 + 7_000);
    fake.port.reply(RESYNC);
    await settle();
    expect(fake.events).toMatchObject([
      { type: "focus", title: "W-1 Jira", ts: T0 },
      { type: "focus", profile: "Work", token: WORK_TOKEN, title: "W-1 Jira", ts: T0 + 7_000 },
    ]);
  });

  it("answers with blur when the browser is not focused, a private window is, or the window cannot be read", async () => {
    oneWindow();
    fake.addWindow({ id: 3, incognito: true });
    fake.addTab({ id: 31, windowId: 3, active: true, incognito: true, url: "https://private.test/", title: "Private" });
    start();
    await settle();
    fake.port.reply(RESYNC); // nothing focused
    await settle();
    for (const w of fake.winList) w.focused = w.id === 3;
    fake.port.reply(RESYNC); // a private window
    await settle();
    fake.windows.getLastFocused = async () => {
      throw new Error("No window");
    };
    fake.port.reply(RESYNC); // unreadable
    await settle();
    expect(fake.events).toEqual([
      { type: "blur", profile: "Work", token: WORK_TOKEN, ts: T0 },
      { type: "blur", profile: "Work", token: WORK_TOKEN, ts: T0 },
      { type: "blur", profile: "Work", token: WORK_TOKEN, ts: T0 },
    ]);
    expect(JSON.stringify(fake.sent)).not.toContain("private.test");
  });

  it("a resync that arrives before the host's hello is answered once the hello arrives", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    fake.autoReply = false;
    start();
    await settle();
    fake.port.reply(RESYNC);
    await settle();
    expect(fake.events).toEqual([]);
    vi.setSystemTime(T0 + 300);
    fake.port.reply(HOST_HELLO);
    await settle();
    expect(fake.events).toMatchObject([{ type: "focus", title: "W-1 Jira", ts: T0 + 300 }]);
  });

  it("is ignored from a port that is no longer the open one", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    start();
    await settle();
    const old = fake.port;
    old.hostDisconnect();
    old.onMessage.fire(RESYNC);
    await settle();
    expect(fake.events).toEqual([]);
  });
});

describe("work turned off", () => {
  it("posts a final blur, dated now, under the old identity before closing the port", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    start();
    await settle();
    fake.focusWindow(1);
    await settle();
    const port = fake.port;
    vi.setSystemTime(T0 + 2_000);
    await fake.storage.local.set({ work: false });
    await settle();
    expect(port.disconnected).toBe(true);
    expect(fake.events.at(-1)).toEqual({ type: "blur", profile: "Work", token: WORK_TOKEN, ts: T0 + 2_000 });
    expect(fake.events).toHaveLength(2);
  });

  it("posts nothing when the host never answered hello", async () => {
    oneWindow();
    fake.autoReply = false;
    start();
    await settle();
    await fake.storage.local.set({ work: false });
    await settle();
    expect(fake.events).toEqual([]);
  });
});

describe("a reset pairing token", () => {
  it("is used at once: the current tab is reported with the new token", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    start();
    await settle();
    const fresh = "cd".repeat(32);
    vi.setSystemTime(T0 + 50);
    await fake.storage.local.set({ token: fresh });
    await settle();
    expect(fake.events).toEqual([
      {
        type: "focus",
        profile: "Work",
        token: fresh,
        url: "https://jira.test/browse/W-1?q=secret",
        title: "W-1 Jira",
        ts: T0 + 50,
      },
    ]);
  });
});

describe("very large tabs", () => {
  it("cuts the url to 2048 bytes and the title to core's 1024 bytes on a character boundary", async () => {
    fake.addWindow({ id: 1, focused: true });
    const url = `https://big.test/${"a".repeat(5000)}`;
    // 1023 ASCII bytes then a 2-byte character straddling the limit.
    const title = `${"t".repeat(1023)}é and more`;
    fake.addTab({ id: 11, windowId: 1, active: true, url, title });
    start();
    await settle();
    fake.focusWindow(1);
    await settle();
    const [msg] = fake.events;
    expect(new TextEncoder().encode(msg!.url as string)).toHaveLength(2048);
    expect(msg!.url).toBe(url.slice(0, 2048));
    expect(msg!.title).toBe("t".repeat(1023));
  });

  it("leaves short and multi-byte values whole", async () => {
    fake.addWindow({ id: 1, focused: true });
    fake.addTab({ id: 11, windowId: 1, active: true, url: "https://ü.test/", title: "Ünïcödé ✓" });
    start();
    await settle();
    fake.focusWindow(1);
    await settle();
    expect(fake.events).toMatchObject([{ url: "https://ü.test/", title: "Ünïcödé ✓" }]);
  });
});

describe("the golden wire fixtures (extensions/browser/fixtures, also parsed by core)", () => {
  it("are what the agent posts: hello, focus and blur", async () => {
    oneWindow();
    start();
    await settle();
    fake.focusWindow(1);
    fake.focusWindow(FakeBrowser.WINDOW_ID_NONE);
    await settle();
    expect(fake.sent).toEqual([extHello, extFocus, extBlur]);
  });

  it("host-hello.json opens the port and host-resync.json asks for a report", async () => {
    oneWindow();
    fake.winList[0]!.focused = true;
    fake.autoReply = false;
    start();
    await settle();
    fake.port.reply(hostHello);
    fake.port.reply(hostResync);
    await settle();
    expect(fake.events).toEqual([extFocus]);
  });

  it("HOST_NAME is protocol.json's hostName, which the installer's test also checks", () => {
    expect(HOST_NAME).toBe(protocolFile.hostName);
  });
});
