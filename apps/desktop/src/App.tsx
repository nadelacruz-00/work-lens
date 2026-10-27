import { useEffect, useRef } from "react";
import { Header } from "./components/Header";
import { WindowEdges } from "./components/WindowEdges";
import { copy } from "./copy";
import { subscribe } from "./ipc/bridge";
import { quitApp } from "./ipc/commands";
import { Shell } from "./layout/Shell";
import { NavProvider, isSettingsAnchor, useNav } from "./layout/nav";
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
        onGoCosts={() => nav.go("costs")}
      >
        <CloseRequested />
        <Shell header={<Header />} />
      </NoticeHost>
      <WindowEdges />
    </>
  );
}

/**
 * Rust asks with `close-requested` when the window is closed during a session
 * and there is no tray to hide to: "Stop session and quit?". One modal at a time.
 */
function CloseRequested() {
  const modal = useModal();
  const command = useCommand();
  const open = useRef(false);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    const ask = async () => {
      if (open.current) return;
      open.current = true;
      const q = copy.window.quit;
      try {
        const yes = await modal.confirm({ title: q.title, body: q.body, confirmLabel: q.confirm, cancelLabel: q.cancel });
        if (yes && active) await command(quitApp());
      } finally {
        open.current = false;
      }
    };
    subscribe("close-requested", () => void ask())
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
