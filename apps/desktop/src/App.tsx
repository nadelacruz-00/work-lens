import { Shell } from "./layout/Shell";
import { NavProvider, isSettingsAnchor, useNav } from "./layout/nav";
import { NoticeHost } from "./notices/NoticeHost";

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
    <NoticeHost
      onOpenSettings={(target) => nav.openSettings(isSettingsAnchor(target) ? target : undefined)}
      onGoCosts={() => nav.go("costs")}
    >
      <Shell />
    </NoticeHost>
  );
}
