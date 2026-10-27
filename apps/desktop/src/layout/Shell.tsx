import { useEffect, useRef, type ReactNode } from "react";
import { Badge } from "../components/primitives/Badge";
import { SettingsSheet } from "../components/SettingsSheet";
import { copy } from "../copy";
import { startSession, stopAndSummarize } from "../ipc/commands";
import { closeWindow } from "../ipc/window";
import { useCommand } from "../notices/NoticeHost";
import { usePairingState } from "../state/pairing";
import { useSessionView } from "../state/session";
import { APP_VERSION } from "../version";
import { Calendar } from "../views/Calendar";
import { Costs } from "../views/Costs";
import { LiveWorkspace } from "../views/LiveWorkspace";
import { Privacy } from "../views/Privacy";
import { VIEW_ORDER, useNav, type ViewId } from "./nav";
import { isTextEntry, matchShortcut, runShortcut } from "./shortcuts";

const VIEWS: Record<ViewId, () => ReactNode> = {
  live: LiveWorkspace,
  privacy: Privacy,
  costs: Costs,
  calendar: Calendar,
};

const ICONS: Record<ViewId, string> = {
  live: "M10 3a7 7 0 100 14 7 7 0 000-14zm0 4v3l2 2",
  privacy: "M10 2l6 2v5c0 4-3 7-6 9-3-2-6-5-6-9V4z",
  costs: "M3 16V9m5 7V4m5 12v-5m5 5V7",
  calendar: "M4 5h12v11H4zM4 8h12M7 3v3m6-3v3",
};

/**
 * Header slot (Task 9), status bar (from NoticeHost, ordered second), the
 * current view and the Settings sheet. Its children join NoticeHost's
 * full-height flex column, ordered header, bar, body.
 */
export function Shell({ header }: { header?: ReactNode }) {
  const nav = useNav();
  const session = useSessionView();
  const pairing = usePairingState();
  const command = useCommand();
  const root = useRef<HTMLDivElement>(null);
  const pending = pairing?.pending.length ?? 0;
  const rail = nav.mode !== "full";
  const View = VIEWS[nav.view];

  // One keydown table (D1). It reads the latest state through a ref so the
  // listener is registered once.
  const latest = useRef({ nav, phase: session?.phase ?? null, command });
  latest.current = { nav, phase: session?.phase ?? null, command };
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const { nav, phase, command } = latest.current;
      // While a notice modal is open NoticeHost makes this subtree inert; the modal owns the keys.
      if (root.current?.closest("[inert]")) return;
      const action = matchShortcut(e);
      if (!action) return;
      if (action !== "dismiss" && isTextEntry(e.target)) return;
      // Held keys must not repeat these; Escape yields to IME composition and to handlers that ran first.
      if (e.repeat && (action === "startStop" || action === "close" || action === "settings")) {
        e.preventDefault();
        return;
      }
      if (action === "dismiss" && (e.isComposing || e.defaultPrevented)) return;
      const quiet = (p: Promise<unknown>) => void command(p).catch(() => undefined);
      if (action === "dismiss") {
        if (nav.settingsOpen) {
          e.preventDefault();
          nav.closeSettings();
        }
      } else if (action === "settings") {
        e.preventDefault();
        nav.openSettings();
      } else if (action === "close") {
        e.preventDefault();
        void closeWindow().catch(() => undefined);
      } else if (action === "startStop") {
        e.preventDefault();
        if (phase === "idle") quiet(startSession());
        else if (phase === "recording" || phase === "paused") quiet(stopAndSummarize());
      } else if (action === "copyForEmail") {
        if (runShortcut("copyForEmail")) e.preventDefault();
      } else {
        e.preventDefault();
        nav.go(action.slice("view:".length) as ViewId);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, []);

  return (
    <div ref={root} className="contents">
      <header className="order-1 h-14 shrink-0 border-b border-hairline" inert={nav.settingsOpen}>
        {header}
      </header>
      <div className="order-3 flex min-h-0 flex-1" inert={nav.settingsOpen}>
        <nav
          aria-label={copy.shell.navLabel}
          data-mode={rail ? "rail" : "full"}
          className={`flex shrink-0 flex-col gap-1 border-r border-hairline bg-surface p-2 ${rail ? "w-14 items-center px-0" : "w-60"}`}
        >
          {VIEW_ORDER.map((id) => {
            const name = copy.shell.views[id];
            const active = nav.view === id;
            return (
              <button
                key={id}
                type="button"
                aria-label={
                  id === "privacy" && pending > 0
                    ? copy.shell.pendingItem.replace("{name}", name).replace("{count}", String(pending))
                    : rail
                      ? name
                      : undefined
                }
                title={rail ? name : undefined}
                aria-current={active ? "page" : undefined}
                onClick={() => nav.go(id)}
                className={`wl-focus relative flex items-center gap-3 rounded-input text-sm transition-colors duration-[120ms] ${
                  rail ? "size-14 justify-center" : "h-11 w-full px-3 text-left"
                } ${active ? "bg-marigold-surface font-semibold text-accent-ink" : "text-text"}`}
              >
                <svg viewBox="0 0 20 20" className="size-5 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
                  <path d={ICONS[id]} />
                </svg>
                {!rail && <span className="flex-1">{name}</span>}
                {id === "privacy" && pending > 0 && (
                  <span className={rail ? "absolute right-1 top-1 scale-75" : ""}>
                    <Badge count={pending} />
                  </span>
                )}
              </button>
            );
          })}
          {!rail && (
            <div className="mt-auto px-3 py-2 font-mono text-xs text-muted">
              {copy.shell.version.replace("{version}", APP_VERSION)}
            </div>
          )}
        </nav>
        <main
          tabIndex={-1}
          data-layout={nav.mode === "stacked" ? "stacked" : undefined}
          className="min-w-0 flex-1 overflow-auto p-6"
        >
          <View />
        </main>
      </div>
      <SettingsSheet open={nav.settingsOpen} anchor={nav.anchor} request={nav.settingsRequest} onClose={nav.closeSettings} />
    </div>
  );
}
