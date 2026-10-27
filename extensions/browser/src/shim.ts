// The one place that knows about `browser.*` (Firefox, Zen) versus
// `chrome.*` (Chromium, Brave, Chrome). Both are promise-based in MV3 for
// every call used here, so the rest of the extension codes against
// `ExtensionApi` and never touches either global.

export interface ExtEvent<L> {
  addListener(listener: L): void;
  removeListener(listener: L): void;
}

export interface Tab {
  id?: number;
  windowId: number;
  active: boolean;
  incognito: boolean;
  url?: string;
  title?: string;
}

export interface Window {
  id?: number;
  focused: boolean;
  incognito: boolean;
}

export interface TabChange {
  url?: string;
  title?: string;
}

export interface StorageChange {
  oldValue?: unknown;
  newValue?: unknown;
}

export interface Port {
  postMessage(message: unknown): void;
  disconnect(): void;
  onMessage: ExtEvent<(message: unknown) => void>;
  onDisconnect: ExtEvent<(port: Port) => void>;
  /** Firefox reports the disconnect reason here. */
  error?: { message?: string } | null;
}

export interface StorageArea {
  get(keys: string[]): Promise<Record<string, unknown>>;
  set(items: Record<string, unknown>): Promise<void>;
}

export interface ExtensionApi {
  runtime: {
    connectNative(application: string): Port;
    getManifest(): { version: string };
    openOptionsPage(): Promise<void>;
    onStartup: ExtEvent<() => void>;
    onInstalled: ExtEvent<(details: { reason: string }) => void>;
    /** Chromium reports the disconnect reason here. */
    lastError?: { message?: string } | undefined;
  };
  tabs: {
    get(tabId: number): Promise<Tab>;
    query(query: { active?: boolean; windowId?: number }): Promise<Tab[]>;
    onActivated: ExtEvent<(info: { tabId: number; windowId: number }) => void>;
    onUpdated: ExtEvent<(tabId: number, change: TabChange, tab: Tab) => void>;
  };
  windows: {
    WINDOW_ID_NONE: number;
    get(windowId: number): Promise<Window>;
    getLastFocused(): Promise<Window>;
    onFocusChanged: ExtEvent<(windowId: number) => void>;
  };
  storage: {
    local: StorageArea;
    onChanged: ExtEvent<(changes: Record<string, StorageChange>, areaName: string) => void>;
  };
}

function hasRuntime(ns: unknown): ns is ExtensionApi {
  return (
    typeof ns === "object" &&
    ns !== null &&
    typeof (ns as { runtime?: { connectNative?: unknown } }).runtime?.connectNative === "function"
  );
}

/**
 * The extension namespace of `scope`: `browser` when it has the extension
 * APIs (Firefox and Zen define both, and `browser` is the native one),
 * else `chrome`.
 */
export function getExtensionApi(
  scope: { browser?: unknown; chrome?: unknown } = globalThis as { browser?: unknown; chrome?: unknown },
): ExtensionApi {
  if (hasRuntime(scope.browser)) return scope.browser;
  if (hasRuntime(scope.chrome)) return scope.chrome;
  throw new Error("worklens: no WebExtension extension API (neither browser.* nor chrome.*)");
}
