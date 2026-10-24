// The background logic: watch tab and window focus, and report the focused
// tab of this browser profile to the WorkLens native host.
//
// * Nothing is sent, and no native port is opened, until the options page
//   has named the profile and marked it work (settings.isActive).
// * Private (incognito) windows and tabs are never reported; focusing one
//   reports `blur`, as does focusing a window that cannot be read
//   (devtools).
// * MV3 service workers sleep, so the port is opened lazily: on start (the
//   worker woke), on runtime.onStartup/onInstalled and on any event. Each
//   connect says `hello`. A disconnect reconnects after 1 s, doubling to
//   30 s; the host's `hello` reply resets the delay.
// * The last focus/blur state is remembered. Events are posted only once
//   the host has answered `hello` on the open port, and after every such
//   answer the last state is posted again (under the current profile
//   name), so a reconnect or a restarted host never loses the final state.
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
}

export interface AgentOptions {
  log?: Logger;
  now?: () => number;
}

export interface Agent {
  /** Resolves once every event received so far has been handled. */
  settled(): Promise<void>;
}

/** A focus state, without the profile identity (added when posted). */
type State = { type: "focus"; url: string | null; title: string | null; ts: number } | { type: "blur"; ts: number };

function errorName(err: unknown): string {
  return err instanceof Error ? err.name : typeof err;
}

export function createAgent(api: ExtensionApi, opts: AgentOptions = {}): Agent {
  const log: Logger = opts.log ?? console;
  const now = opts.now ?? Date.now;

  let settings: Settings | null = null;
  let port: Port | null = null;
  /** The open port's host has answered `hello`. */
  let ready = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let backoff = MIN_BACKOFF_MS;
  /** The latest focus/blur state, re-sent after every answered hello. */
  let last: State | null = null;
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

  function message(s: Settings & { token: string }, state: State): Record<string, unknown> {
    const id = { profile: s.profile, token: s.token };
    return state.type === "focus"
      ? { type: "focus", ...id, url: state.url, title: state.title, ts: state.ts }
      : { type: "blur", ...id, ts: state.ts };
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
    ready = false;
    p.onMessage.addListener((msg) => onHostMessage(p, msg));
    p.onDisconnect.addListener(() => {
      if (port !== p) return;
      port = null;
      ready = false;
      const reason = p.error?.message ?? api.runtime.lastError?.message ?? "unknown reason";
      log.warn("worklens: native host disconnected:", reason);
      scheduleReconnect();
    });
    post(p, {
      type: "hello",
      profile: settings.profile,
      token: settings.token,
      extVersion: api.runtime.getManifest().version,
    });
  }

  /** Forgets `p` (if it is the open port) and retries later. */
  function dropPort(p: Port): void {
    if (port !== p) return;
    port = null;
    ready = false;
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

  /** The profile stopped being an active work profile: stop everything. */
  function closePort(): void {
    if (timer) clearTimeout(timer);
    timer = null;
    last = null;
    ready = false;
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
    if (port !== p) return;
    if (typeof msg !== "object" || msg === null || (msg as { type?: unknown }).type !== "hello") return;
    const protocol = (msg as { protocol?: unknown }).protocol;
    if (protocol !== PROTOCOL) {
      log.warn("worklens: native host speaks protocol", protocol, "but this extension speaks", PROTOCOL);
      dropPort(p);
      return;
    }
    ready = true;
    backoff = MIN_BACKOFF_MS;
    if (last && isActive(settings)) post(p, message(settings, last));
  }

  function send(state: State): void {
    last = state;
    if (!port) {
      connect();
      return;
    }
    if (ready && isActive(settings)) post(port, message(settings, state));
  }

  // ---- events ------------------------------------------------------------

  const blur = (ts: number): State => ({ type: "blur", ts });

  /** `focus` for a normal tab, `blur` for a private window or tab. */
  function report(win: Window, tab: Tab | undefined, ts: number): void {
    if (win.incognito || !tab || tab.incognito) {
      send(blur(ts));
      return;
    }
    send({ type: "focus", url: tab.url ?? null, title: tab.title ?? null, ts });
  }

  async function activeTab(windowId: number): Promise<Tab | undefined> {
    const [tab] = await api.tabs.query({ active: true, windowId });
    return tab;
  }

  async function onWindowFocus(windowId: number, ts: number): Promise<void> {
    if (!isActive(await current())) return;
    if (windowId === api.windows.WINDOW_ID_NONE) {
      send(blur(ts));
      return;
    }
    let win: Window;
    let tab: Tab | undefined;
    try {
      win = await api.windows.get(windowId);
      tab = await activeTab(windowId);
    } catch {
      // A focused window we cannot read (devtools, closed meanwhile).
      send(blur(ts));
      return;
    }
    report(win, tab, ts);
  }

  async function onTabActivated(tabId: number, windowId: number, ts: number): Promise<void> {
    if (!isActive(await current())) return;
    const win = await api.windows.get(windowId);
    if (!win.focused) return;
    let tab: Tab;
    try {
      tab = await api.tabs.get(tabId);
    } catch {
      send(blur(ts));
      return;
    }
    report(win, tab, ts);
  }

  async function onTabUpdated(tab: Tab, ts: number): Promise<void> {
    if (!isActive(await current()) || !tab.active || tab.incognito) return;
    const win = await api.windows.get(tab.windowId);
    if (!win.focused || win.incognito) return;
    report(win, tab, ts);
  }

  /** The focused window's active tab, or `blur` when the browser is not focused. */
  async function reportCurrent(ts: number): Promise<void> {
    if (!isActive(await current())) return;
    const win = await api.windows.getLastFocused();
    if (!win.focused || win.id === undefined) {
      send(blur(ts));
      return;
    }
    report(win, await activeTab(win.id), ts);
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
