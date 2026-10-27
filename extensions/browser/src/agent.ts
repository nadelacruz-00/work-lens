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
// * A host `resync` (sent when the host connects to the app, or forwarded
//   from the app on Start/Resume) is answered by reporting the current tab
//   now, freshly dated: focus, or blur when the browser is not focused, a
//   private window is, or the window cannot be read. One that arrives
//   before the host's `hello` is answered right after it.
// * Turning "work" off posts a final blur (dated now) before the port
//   closes; a new pairing token (Reset pairing) reports the current tab at
//   once, so the app shows the pairing request.
// * URLs are cut to 2048 bytes and titles to 1024 (core's limits, from
//   protocol.json) on a character boundary, so a huge tab never makes a
//   message the host must drop.
// * Events are handled one at a time in arrival order; the timestamp is
//   taken when the event arrives.
// * URLs, titles and the token are never logged.

import protocolFile from "../protocol.json";
import type { ExtensionApi, Port, Tab, TabChange, Window } from "./shim";
import { isActive, loadSettings, type Settings } from "./settings";

export const HOST_NAME: string = protocolFile.hostName;
export const PROTOCOL: number = protocolFile.protocol;
export const MAX_URL_BYTES: number = protocolFile.maxUrlBytes;
export const MAX_TITLE_BYTES: number = protocolFile.maxTitleBytes;
export const MIN_BACKOFF_MS = 1_000;
export const MAX_BACKOFF_MS = 30_000;

/** What the extension posts (core::browser_protocol::BrowserMessage). */
export type ExtensionMessage =
  | { type: "hello"; profile: string | null; token: string | null; extVersion: string }
  | { type: "focus"; profile: string; token: string; url: string | null; title: string | null; ts: number }
  | { type: "blur"; profile: string; token: string; ts: number };

/**
 * What the host sends (core::browser_protocol::HostReply). Unknown types
 * are ignored, so a newer host can add more.
 */
export type HostMessage = { type: "hello"; hostVersion: string; protocol: number } | { type: "resync" };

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

const blur = (ts: number): State => ({ type: "blur", ts });

function errorName(err: unknown): string {
  return err instanceof Error ? err.name : typeof err;
}

/** `text` cut to at most `max` UTF-8 bytes, never inside a character. */
export function truncateUtf8(text: string, max: number): string {
  const bytes = new TextEncoder().encode(text);
  if (bytes.length <= max) return text;
  let end = max;
  // Back up over continuation bytes (10xxxxxx) to a character start.
  while (end > 0 && (bytes[end]! & 0xc0) === 0x80) end--;
  return new TextDecoder().decode(bytes.subarray(0, end));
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
  /** The open port's host asked for a resync before answering hello. */
  let resyncPending = false;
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

  function message(s: Settings & { token: string }, state: State): ExtensionMessage {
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
    resyncPending = false;
    p.onMessage.addListener((msg) => onHostMessage(p, msg));
    p.onDisconnect.addListener(() => {
      if (port !== p) return;
      port = null;
      ready = false;
      const reason = p.error?.message ?? api.runtime.lastError?.message ?? "unknown reason";
      log.warn("worklens: native host disconnected:", reason);
      scheduleReconnect();
    });
    const hello: ExtensionMessage = {
      type: "hello",
      profile: settings.profile,
      token: settings.token,
      extVersion: api.runtime.getManifest().version,
    };
    post(p, hello);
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

  /**
   * The profile stopped being an active work profile: stop everything. When
   * the host is listening, a final blur under the old identity (`was`)
   * first, so the app does not keep the profile's tab open.
   */
  function closePort(was: Settings | null): void {
    if (timer) clearTimeout(timer);
    timer = null;
    if (port && ready && isActive(was)) post(port, message(was, blur(now())));
    last = null;
    ready = false;
    resyncPending = false;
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
    if (port !== p || typeof msg !== "object" || msg === null) return;
    const type = (msg as { type?: unknown }).type as HostMessage["type"] | undefined;
    if (type === "resync") {
      // Dated when it arrives, like any event.
      const ts = now();
      if (ready) enqueue(() => reportCurrent(ts));
      else resyncPending = true;
      return;
    }
    if (type !== "hello") return;
    const protocol = (msg as { protocol?: unknown }).protocol;
    if (protocol !== PROTOCOL) {
      log.warn("worklens: native host speaks protocol", protocol, "but this extension speaks", PROTOCOL);
      dropPort(p);
      return;
    }
    ready = true;
    backoff = MIN_BACKOFF_MS;
    if (last && isActive(settings)) post(p, message(settings, last));
    if (resyncPending) {
      resyncPending = false;
      const ts = now();
      enqueue(() => reportCurrent(ts));
    }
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

  /** `focus` for a normal tab (url and title cut to core's limits), `blur` for a private window or tab. */
  function report(win: Window, tab: Tab | undefined, ts: number): void {
    if (win.incognito || !tab || tab.incognito) {
      send(blur(ts));
      return;
    }
    const url = tab.url === undefined ? null : truncateUtf8(tab.url, MAX_URL_BYTES);
    const title = tab.title === undefined ? null : truncateUtf8(tab.title, MAX_TITLE_BYTES);
    send({ type: "focus", url, title, ts });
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

  /**
   * The focused window's active tab, or `blur` when the browser is not
   * focused or the window cannot be read.
   */
  async function reportCurrent(ts: number): Promise<void> {
    if (!isActive(await current())) return;
    let win: Window;
    let tab: Tab | undefined;
    try {
      win = await api.windows.getLastFocused();
      if (!win.focused || win.id === undefined) {
        send(blur(ts));
        return;
      }
      tab = await activeTab(win.id);
    } catch {
      send(blur(ts));
      return;
    }
    report(win, tab, ts);
  }

  async function connectIfActive(): Promise<void> {
    await current();
    connect();
  }

  async function reload(): Promise<void> {
    const was = settings;
    settings = await loadSettings(api.storage.local);
    if (!isActive(settings)) {
      closePort(was);
      return;
    }
    if (!isActive(was)) {
      connect();
      await reportCurrent(now());
    } else if (was.token !== settings.token) {
      // Reset pairing: the app learns the new token (a pairing request) now.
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
