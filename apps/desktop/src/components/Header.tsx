import type { ReactNode } from "react";
import { copy } from "../copy";
import { useNow } from "../hooks/useNow";
import { closeWindow, minimizeWindow } from "../ipc/window";
import { useNav } from "../layout/nav";
import { CostPill } from "./CostPill";
import { StatusPill } from "./StatusPill";

const DATE = new Intl.DateTimeFormat("en-GB", { weekday: "short", day: "numeric", month: "short" });

const GLYPH =
  "wl-focus flex size-8 items-center justify-center rounded-full border border-hairline bg-surface text-text transition-colors duration-[120ms] hover:bg-marigold-surface";

function Glyph({ label, onClick, path }: { label: string; onClick: () => void; path: string }) {
  return (
    <button type="button" aria-label={label} title={label} onClick={onClick} className={GLYPH}>
      <svg viewBox="0 0 20 20" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
        <path d={path} />
      </svg>
    </button>
  );
}

/**
 * The titlebar (`decorations: false`). The root and every non-interactive
 * direct child carry `data-tauri-drag-region` (it applies to the element that
 * carries it only), text inside is `pointer-events: none` so a press on it
 * lands on the region, and buttons never carry it. Double-click on a region
 * maximises (Tauri's drag script). No maximise glyph.
 */
export function Header({ evidenceSlot }: { evidenceSlot?: ReactNode }) {
  const nav = useNav();
  const now = useNow(60_000);
  const quiet = (p: Promise<void>) => void p.catch(() => undefined);
  return (
    <div data-testid="header" data-tauri-drag-region className="flex h-full select-none items-center gap-4 px-4">
      <div data-tauri-drag-region className="flex min-w-0 flex-1 flex-col justify-center gap-0.5">
        <StatusPill />
        {evidenceSlot && <div className="pointer-events-none truncate font-mono text-[13px] text-text empty:hidden has-[>span:empty]:hidden">{evidenceSlot}</div>}
      </div>
      <div data-tauri-drag-region className="flex flex-1 justify-center">
        <span className="pointer-events-none font-mono text-sm text-text">{DATE.format(now)}</span>
      </div>
      <div data-tauri-drag-region className="flex flex-1 items-center justify-end gap-2">
        <CostPill />
        <Glyph
          label={copy.header.settings}
          onClick={() => nav.openSettings()}
          path="M10 7a3 3 0 100 6 3 3 0 000-6zm0-4v2m0 10v2m7-7h-2M5 10H3m11.9-4.9-1.4 1.4M6.5 13.5l-1.4 1.4m9.8 0-1.4-1.4M6.5 6.5 5.1 5.1"
        />
        <Glyph label={copy.header.minimise} onClick={() => quiet(minimizeWindow())} path="M5 10h10" />
        <Glyph label={copy.header.close} onClick={() => quiet(closeWindow())} path="M6 6l8 8M14 6l-8 8" />
      </div>
    </div>
  );
}
