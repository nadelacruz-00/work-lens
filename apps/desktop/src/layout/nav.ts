import { createContext, createElement, useCallback, useContext, useMemo, useState, type ReactNode } from "react";
import { useMediaQuery } from "../hooks/useMediaQuery";

export type ViewId = "live" | "privacy" | "costs" | "calendar";
export type SettingsAnchor = "openrouter" | "browser-helper" | "capture" | "diagnostics";
export type LayoutMode = "full" | "rail" | "stacked";

export const VIEW_ORDER: ViewId[] = ["live", "privacy", "costs", "calendar"];
/** The Settings sheet's section order. */
export const SETTINGS_ORDER: SettingsAnchor[] = ["openrouter", "browser-helper", "capture", "diagnostics"];

export const isSettingsAnchor = (v: string): v is SettingsAnchor => (SETTINGS_ORDER as string[]).includes(v);

/** The layout for the current width: below 1200 px a rail, below 1100 px stacked too. Call it like a hook. */
export function layoutMode(): LayoutMode {
  const rail = useMediaQuery("(max-width: 1199px)");
  const stacked = useMediaQuery("(max-width: 1099px)");
  return stacked ? "stacked" : rail ? "rail" : "full";
}

export interface Nav {
  view: ViewId;
  anchor: string | null;
  go(view: ViewId, anchor?: string): void;
  openSettings(anchor?: SettingsAnchor): void;
  closeSettings(): void;
  settingsOpen: boolean;
  /** Bumps on every openSettings call, so the sheet re-scrolls for a repeated anchor. */
  settingsRequest: number;
  /** Bumps on every go call, so a view re-focuses its anchor when the same one is asked for again. */
  goRequest: number;
  mode: LayoutMode;
}

const NavContext = createContext<Nav | null>(null);

export function NavProvider({ children }: { children: ReactNode }) {
  const [view, setView] = useState<ViewId>("live");
  const [anchor, setAnchor] = useState<string | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsRequest, setSettingsRequest] = useState(0);
  const [goRequest, setGoRequest] = useState(0);
  const mode = layoutMode();

  const go = useCallback((next: ViewId, to?: string) => {
    setView(next);
    setAnchor(to ?? null);
    setSettingsOpen(false);
    setGoRequest((n) => n + 1);
  }, []);
  const openSettings = useCallback((to?: SettingsAnchor) => {
    setAnchor(to ?? null);
    setSettingsOpen(true);
    setSettingsRequest((n) => n + 1);
  }, []);
  const closeSettings = useCallback(() => {
    setSettingsOpen(false);
    setAnchor(null);
  }, []);

  const value = useMemo<Nav>(
    () => ({ view, anchor, go, openSettings, closeSettings, settingsOpen, settingsRequest, goRequest, mode }),
    [view, anchor, go, openSettings, closeSettings, settingsOpen, settingsRequest, goRequest, mode],
  );
  return createElement(NavContext.Provider, { value }, children);
}

export function useNav(): Nav {
  const nav = useContext(NavContext);
  if (!nav) throw new Error("useNav needs a NavProvider");
  return nav;
}

/** The navigation when a provider is mounted, else null (settings sections render in isolation in tests). */
export function useNavIfMounted(): Nav | null {
  return useContext(NavContext);
}
