// A fake WebExtension namespace for tests: the subset of `browser.*` /
// `chrome.*` the extension uses, with helpers to fire events and inspect
// what was sent over the native port. No real browser is involved.

type Listener = (...args: never[]) => unknown;

export class FakeEvent<L extends Listener> {
  listeners: L[] = [];
  addListener(l: L): void {
    this.listeners.push(l);
  }
  removeListener(l: L): void {
    this.listeners = this.listeners.filter((x) => x !== l);
  }
  hasListener(l: L): boolean {
    return this.listeners.includes(l);
  }
  fire(...args: Parameters<L>): void {
    for (const l of [...this.listeners]) l(...args);
  }
}

export class FakePort {
  name: string;
  posted: unknown[] = [];
  disconnected = false;
  error: { message: string } | null = null;
  onMessage = new FakeEvent<(msg: unknown) => void>();
  onDisconnect = new FakeEvent<(port: FakePort) => void>();

  private onPost: (port: FakePort, msg: Record<string, unknown>) => void;

  constructor(name: string, onPost: (port: FakePort, msg: Record<string, unknown>) => void = () => {}) {
    this.name = name;
    this.onPost = onPost;
  }
  postMessage(msg: unknown): void {
    if (this.disconnected) throw new Error("Attempting to use a disconnected port object");
    // Structured clone, like the real port.
    const copy = JSON.parse(JSON.stringify(msg));
    this.posted.push(copy);
    this.onPost(this, copy);
  }
  disconnect(): void {
    this.disconnected = true;
  }
  /** The host went away (exited, not installed, ...). */
  hostDisconnect(message = "Native host has exited."): void {
    this.disconnected = true;
    this.error = { message };
    this.onDisconnect.fire(this);
  }
  /** A message from the host. */
  reply(msg: unknown): void {
    this.onMessage.fire(msg);
  }
}

export interface FakeTab {
  id: number;
  windowId: number;
  active: boolean;
  incognito: boolean;
  url?: string;
  title?: string;
}

export interface FakeWindow {
  id: number;
  focused: boolean;
  incognito: boolean;
}

export class FakeBrowser {
  static WINDOW_ID_NONE = -1;
  ports: FakePort[] = [];
  connectCalls: string[] = [];
  store: Record<string, unknown> = {};
  winList: FakeWindow[] = [];
  tabList: FakeTab[] = [];
  optionsOpened = 0;
  version = "0.1.0";
  /** The fake host answers each `hello` (asynchronously, like a real host). */
  autoReply = true;

  runtime = {
    connectNative: (name: string): FakePort => {
      this.connectCalls.push(name);
      const port = new FakePort(name, (p, msg) => {
        if (!this.autoReply || msg.type !== "hello") return;
        queueMicrotask(() => {
          if (!p.disconnected) p.reply(HOST_HELLO);
        });
      });
      this.ports.push(port);
      return port;
    },
    getManifest: () => ({ version: this.version }),
    openOptionsPage: async (): Promise<void> => {
      this.optionsOpened += 1;
    },
    onStartup: new FakeEvent<() => void>(),
    onInstalled: new FakeEvent<(details: { reason: string }) => void>(),
    lastError: undefined as { message?: string } | undefined,
  };

  tabs = {
    get: async (tabId: number): Promise<FakeTab> => {
      const t = this.tabList.find((x) => x.id === tabId);
      if (!t) throw new Error(`No tab with id: ${tabId}`);
      return { ...t };
    },
    query: async (q: { active?: boolean; windowId?: number }): Promise<FakeTab[]> =>
      this.tabList
        .filter((t) => q.active === undefined || t.active === q.active)
        .filter((t) => q.windowId === undefined || t.windowId === q.windowId)
        .map((t) => ({ ...t })),
    onActivated: new FakeEvent<(info: { tabId: number; windowId: number }) => void>(),
    onUpdated: new FakeEvent<
      (tabId: number, change: { url?: string; title?: string; status?: string }, tab: FakeTab) => void
    >(),
  };

  windows = {
    WINDOW_ID_NONE: FakeBrowser.WINDOW_ID_NONE,
    get: async (windowId: number): Promise<FakeWindow> => {
      const w = this.winList.find((x) => x.id === windowId);
      if (!w) throw new Error(`No window with id: ${windowId}`);
      return { ...w };
    },
    getLastFocused: async (): Promise<FakeWindow> => {
      const w = this.winList.find((x) => x.focused) ?? this.winList[0];
      if (!w) throw new Error("No windows");
      return { ...w };
    },
    onFocusChanged: new FakeEvent<(windowId: number) => void>(),
  };

  storage = {
    local: {
      get: async (keys: string[]): Promise<Record<string, unknown>> => {
        const out: Record<string, unknown> = {};
        for (const k of keys) if (k in this.store) out[k] = this.store[k];
        return out;
      },
      set: async (items: Record<string, unknown>): Promise<void> => {
        const changes: Record<string, { oldValue?: unknown; newValue?: unknown }> = {};
        for (const [k, v] of Object.entries(items)) {
          changes[k] = { oldValue: this.store[k], newValue: v };
          this.store[k] = v;
        }
        this.storage.onChanged.fire(changes, "local");
      },
    },
    onChanged: new FakeEvent<
      (changes: Record<string, { oldValue?: unknown; newValue?: unknown }>, area: string) => void
    >(),
  };

  /** The last native port opened. */
  get port(): FakePort {
    const p = this.ports.at(-1);
    if (!p) throw new Error("no native port was opened");
    return p;
  }

  /** Everything posted on every port, in order. */
  get sent(): unknown[] {
    return this.ports.flatMap((p) => p.posted);
  }

  /** Posted messages other than `hello`. */
  get events(): Array<Record<string, unknown>> {
    return (this.sent as Array<Record<string, unknown>>).filter((m) => m.type !== "hello");
  }

  addWindow(w: Partial<FakeWindow> & { id: number }): void {
    this.winList.push({ focused: false, incognito: false, ...w });
  }

  addTab(t: Partial<FakeTab> & { id: number; windowId: number }): FakeTab {
    const tab = { active: false, incognito: false, ...t };
    this.tabList.push(tab);
    return tab;
  }

  focusWindow(windowId: number): void {
    for (const w of this.winList) w.focused = w.id === windowId;
    this.windows.onFocusChanged.fire(windowId);
  }
}

export const WORK_TOKEN = "ab".repeat(32);

/** The WorkLens host's answer to `hello`. */
export const HOST_HELLO = { type: "hello", hostVersion: "0.1.0", protocol: 1 };

/** Storage of a profile named "Work" marked as work, with a token. */
export function workStore(): Record<string, unknown> {
  return { profile: "Work", work: true, token: WORK_TOKEN };
}
