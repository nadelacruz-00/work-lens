import { useEffect, useRef } from "react";
import { Header } from "./components/Header";
import { WindowEdges } from "./components/WindowEdges";
import { copy } from "./copy";
import { subscribe } from "./ipc/bridge";
import { quitApp } from "./ipc/commands";
import { Shell } from "./layout/Shell";
import { NavProvider, isSettingsAnchor, useNav } from "./layout/nav";
import { EvidenceLine } from "./live/EvidenceLine";
import { NoticeHost, useCommand, useModal } from "./notices/NoticeHost";

// NavProvider sits outside NoticeHost so the status bar's actions can navigate.
export default function App() {
  return (
    <NavProvider>
      <Frame />
    </NavProvider>
  );
}

function Frame() {
  const nav = useNav();
  return (
    <>
      <NoticeHost
        onOpenSettings={(target) => nav.openSettings(isSettingsAnchor(target) ? target : undefined)}
        onGoCosts={() => nav.go("costs", "costs-cap")}
      >
        <CloseRequested />
        <Shell header={<Header evidenceSlot={<EvidenceLine />} />} />
      </NoticeHost>
      <WindowEdges />
    </>
  );
}

/**
 * Rust asks with `close-requested` (payload: the session phase) when the window
 * is closed during a session and there is no tray to hide to: "Stop session and
 * quit?". While summarising, the body says the summary is cancelled. One modal
 * at a time.
 */
function CloseRequested() {
  const modal = useModal();
  const command = useCommand();
  const open = useRef(false);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    const ask = async (phase: string | null) => {
      if (open.current) return;
      open.current = true;
      const q = copy.window.quit;
      const summarizing = phase === "summarizing";
      try {
        const yes = await modal.confirm({
          title: q.title,
          body: summarizing ? q.bodySummarizing : q.body,
          confirmLabel: q.confirm,
          cancelLabel: summarizing ? q.cancelSummarizing : q.cancel,
        });
        if (yes && active) await command(quitApp());
      } finally {
        open.current = false;
      }
    };
    subscribe<string | null>("close-requested", (phase) => void ask(typeof phase === "string" ? phase : null))
      .then((u) => {
        if (active) unlisten = u;
        else u();
      })
      .catch(() => undefined);
    return () => {
      active = false;
      unlisten?.();
    };
  }, [modal, command]);
  return null;
}
