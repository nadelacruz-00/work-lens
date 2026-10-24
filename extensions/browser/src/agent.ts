// The background logic: watch tab and window focus, and report the focused
// tab of this browser profile to the WorkLens native host.
//
// * Nothing is sent, and no native port is opened, until the options page
//   has named the profile and marked it work (settings.isActive).
// * Private (incognito) windows and tabs are never reported; focusing one
//   reports `blur`.
// * MV3 service workers sleep, so the port is opened lazily: on start (the
//   worker woke), on runtime.onStartup/onInstalled and on any event. Each
//   connect says `hello`. A disconnect reconnects after 1 s, doubling to
//   30 s; the host's `hello` reply resets the delay.
// * Events are handled one at a time in arrival order; the timestamp is
//   taken when the event arrives.
// * URLs, titles and the token are never logged.

import protocolFile from "../protocol.json";
import type { ExtensionApi, Port, Tab, TabChange, Window } from "./shim";
import { isActive, loadSettings, type Settings } from "./settings";

export const HOST_NAME = "com.nadelacruz.worklens";
export const PROTOCOL: number = protocolFile.protocol;
export const MIN_BACKOFF_MS = 1_000;
export const MAX_BACKOFF_MS = 30_000;

export interface Logger {
  warn(...args: unknown[]): void;
  info(...args: unknown[]): void;
}

export interface AgentOptions {
  log?: Logger;
  now?: () => number;
}

export interface Agent {
  /** Resolves once every event received so far has been handled. */
  settled(): Promise<void>;
}

type Identity = { profile: string; token: string };
type Outgoing =
  | ({ type: "focus"; url: string | null; title: string | null; ts: number } & Identity)
  | ({ type: "blur"; ts: number } & Identity);

function errorName(err: unknown): string {
  return err instanceof Error ? err.name : typeof err;
}

export function createAgent(api: ExtensionApi, opts: AgentOptions = {}): Agent {
  const log: Logger = opts.log ?? console;
  const now = opts.now ?? Date.now;

  let settings: Settings | null = null;
  let port: Port | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let backoff = MIN_BACKOFF_MS;
  /** The latest event that arrived while no port was open. */
  let pending: Outgoing | null = null;
  let queue: Promise<void> = Promise.resolve();

  function enqueue(task: () => Promise<void> | void): void {
    queue = queue.then(task).catch((err: unknown) => {
      // Lookups fail when a tab or window closed meanwhile; say only what kind.
      log.warn("worklens: event handling failed:", errorName(err));
    });
  }

  async function current(): Promise<Settings> {
    settings ??= await loadSettings(api.storage.local);
    return settings;
  }

  function identity(s: Settings & { token: string }): Identity {
    return { profile: s.profile, token: s.token };
  }

  // ---- native port -------------------------------------------------------

  function post(p: Port, msg: unknown): boolean {
    try {
      p.postMessage(msg);
      return true;
    } catch (err) {
      log.warn("worklens: posting to the native host failed:", errorName(err));
      dropPort(p);
      return false;
    }
  }

  function connect(): void {
    if (port || timer || !isActive(settings)) return;
    let p: Port;
    try {
      p = api.runtime.connectNative(HOST_NAME);
    } catch (err) {
      log.warn("worklens: cannot reach the native host:", errorName(err));
      scheduleReconnect();
      return;
    }
    port = p;
    p.onMessage.addListener((msg) => onHostMessage(p, msg));
    p.onDisconnect.addListener(() => {
      if (port !== p) return;
      port = null;
      const reason = p.error?.message ?? api.runtime.lastError?.message ?? "unknown reason";
      log.warn("worklens: native host disconnected:", reason);
      scheduleReconnect();
    });
    const hello = {
      type: "hello",
      ...identity(settings),
      extVersion: api.runtime.getManifest().version,
    };
    if (!post(p, hello)) return;
    if (pending) {
      const msg = pending;
      pending = null;
      if (!post(p, msg)) pending = msg;
    }
  }

  /** Forgets `p` (if it is the open port) and retries later. */
  function dropPort(p: Port): void {
    if (port !== p) return;
    port = null;
    try {
      p.disconnect();
    } catch {
      // Already gone.
    }
    scheduleReconnect();
  }

  function scheduleReconnect(): void {
    if (timer || !isActive(settings)) return;
    const delay = backoff;
    backoff = Math.min(backoff * 2, MAX_BACKOFF_MS);
    timer = setTimeout(() => {
      timer = null;
      enqueue(connect);
    }, delay);
  }

  function closePort(): void {
    if (timer) clearTimeout(timer);
    timer = null;
    pending = null;
    backoff = MIN_BACKOFF_MS;
    const p = port;
    port = null;
    try {
      p?.disconnect();
    } catch {
      // Already gone.
    }
  }

  function onHostMessage(p: Port, msg: unknown): void {
    if (typeof msg !== "object" || msg === null || (msg as { type?: unknown }).type !== "hello") return;
    const protocol = (msg as { protocol?: unknown }).protocol;
    if (protocol === PROTOCOL) {
      backoff = MIN_BACKOFF_MS;
      return;
    }
    log.warn("worklens: native host speaks protocol", protocol, "but this extension speaks", PROTOCOL);
    dropPort(p);
  }

  function send(msg: Outgoing): void {
    if (!port) {
      pending = msg;
      connect();
      return;
    }
    if (!post(port, msg)) pending = msg;
  }

  // ---- events ------------------------------------------------------------

  /** `focus` for a normal tab, `blur` for a private window or tab. */
  function report(s: Settings & { token: string }, win: Window, tab: Tab | undefined, ts: number): void {
    if (win.incognito || !tab || tab.incognito) {
      send({ type: "blur", ...identity(s), ts });
      return;
    }
    send({ type: "focus", ...identity(s), url: tab.url ?? null, title: tab.title ?? null, ts });
  }

  async function activeTab(windowId: number): Promise<Tab | undefined> {
    const [tab] = await api.tabs.query({ active: true, windowId });
    return tab;
  }

  async function onWindowFocus(windowId: number, ts: number): Promise<void> {
    const s = await current();
    if (!isActive(s)) return;
    if (windowId === api.windows.WINDOW_ID_NONE) {
      send({ type: "blur", ...identity(s), ts });
      return;
    }
    const win = await api.windows.get(windowId);
    report(s, win, await activeTab(windowId), ts);
  }

  async function onTabActivated(tabId: number, windowId: number, ts: number): Promise<void> {
    const s = await current();
    if (!isActive(s)) return;
    const win = await api.windows.get(windowId);
    if (!win.focused) return;
    report(s, win, await api.tabs.get(tabId), ts);
  }

  async function onTabUpdated(tab: Tab, ts: number): Promise<void> {
    const s = await current();
    if (!isActive(s) || !tab.active || tab.incognito) return;
    const win = await api.windows.get(tab.windowId);
    if (!win.focused || win.incognito) return;
    report(s, win, tab, ts);
  }

  /** The focused window's active tab, or `blur` when the browser is not focused. */
  async function reportCurrent(ts: number): Promise<void> {
    const s = await current();
    if (!isActive(s)) return;
    const win = await api.windows.getLastFocused();
    if (!win.focused || win.id === undefined) {
      send({ type: "blur", ...identity(s), ts });
      return;
    }
    report(s, win, await activeTab(win.id), ts);
  }

  async function connectIfActive(): Promise<void> {
    await current();
    connect();
  }

  async function reload(): Promise<void> {
    const wasActive = isActive(settings);
    settings = await loadSettings(api.storage.local);
    if (!isActive(settings)) {
      closePort();
      return;
    }
    if (!wasActive) {
      connect();
      await reportCurrent(now());
    }
  }

  api.windows.onFocusChanged.addListener((windowId) => {
    const ts = now();
    enqueue(() => onWindowFocus(windowId, ts));
  });
  api.tabs.onActivated.addListener(({ tabId, windowId }) => {
    const ts = now();
    enqueue(() => onTabActivated(tabId, windowId, ts));
  });
  api.tabs.onUpdated.addListener((_tabId, change: TabChange, tab) => {
    if (!("url" in change) && !("title" in change)) return;
    const ts = now();
    enqueue(() => onTabUpdated(tab, ts));
  });
  api.storage.onChanged.addListener((_changes, area) => {
    if (area === "local") enqueue(reload);
  });
  api.runtime.onStartup.addListener(() => enqueue(connectIfActive));
  api.runtime.onInstalled.addListener(({ reason }) => {
    if (reason === "install") {
      api.runtime.openOptionsPage().catch((err: unknown) => {
        log.warn("worklens: cannot open the options page:", errorName(err));
      });
    }
    enqueue(connectIfActive);
  });

  // The worker (re)started: connect now if this is a work profile.
  enqueue(connectIfActive);

  return { settled: () => queue };
}
