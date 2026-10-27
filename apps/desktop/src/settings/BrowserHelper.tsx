import { useEffect, useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { StatusDot } from "../components/primitives/StatusDot";
import { copy } from "../copy";
import { getHelperStatus, installBrowserHelper } from "../ipc/commands";
import type { HelperStatus } from "../ipc/types";
import { useCommand } from "../notices/NoticeHost";

const h = copy.settings.helper;

const label = (family: string): string =>
  Object.hasOwn(h.browsers, family) ? h.browsers[family as keyof typeof h.browsers] : family;

/** One row per detected browser: its helper state and the one action that fixes it. */
export function BrowserHelper() {
  const command = useCommand();
  // undefined while loading; null when the CLI didn't answer.
  const [status, setStatus] = useState<HelperStatus | null | undefined>(undefined);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let active = true;
    getHelperStatus()
      .then((s) => active && setStatus(s))
      .catch(() => active && setStatus(null));
    return () => {
      active = false;
    };
  }, []);

  const install = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const next = await command(installBrowserHelper());
      if (next) setStatus(next);
    } catch {
      // Not a validation command.
    } finally {
      setBusy(false);
    }
  };

  if (status === undefined) return <p className="text-sm text-muted">{h.checking}</p>;
  if (status === null) return <p className="text-sm text-muted">{h.unavailable}</p>;
  if (status.browsers.length === 0) return <p className="text-sm text-muted">{h.none}</p>;

  return (
    <ul className="flex min-w-0 flex-col gap-2">
      {status.browsers.map((b) => (
        <li key={b.family} className="flex min-w-0 items-center gap-3">
          <StatusDot tone={b.state === "installed" ? "sage" : "marigold"} pulse={false} />
          <span className="min-w-0 flex-1 truncate text-sm text-text">{label(b.family)}</span>
          <span className="text-sm text-muted">{h[b.state]}</span>
          {b.state !== "installed" && (
            <PillButton variant="secondary" className="h-8 px-4" disabled={busy} onClick={() => void install()}>
              {b.state === "outdated" ? h.reinstall : h.install}
            </PillButton>
          )}
        </li>
      ))}
    </ul>
  );
}
