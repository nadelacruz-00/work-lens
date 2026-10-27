import { EmptyState } from "../components/EmptyState";
import { useState } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { copy } from "../copy";
import { fill } from "../format";
import { pickWindowToHide, unhideApp } from "../ipc/commands";
import type { HiddenAppView } from "../ipc/types";
import { useCommand, useToast } from "../notices/NoticeHost";

/**
 * The extension's hidden apps with Unhide, and the window picker. Hiding is
 * forward-only for what is already summarised (the note says so). Without
 * the GNOME extension there is no list to show or change.
 */
export function HiddenApps({ apps, onChanged }: { apps: HiddenAppView[] | null; onChanged: () => void }) {
  const h = copy.privacy.hidden;
  const command = useCommand();
  const toast = useToast();
  const [busy, setBusy] = useState(false);

  if (apps === null) return <p className="text-sm text-muted">{h.unavailable}</p>;

  const guarded = async (action: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try {
      await action();
    } finally {
      setBusy(false);
    }
  };

  const choose = () =>
    guarded(async () => {
      const label = await command(pickWindowToHide());
      if (!label) return;
      toast.push(fill(h.hiddenToast, { app: label }));
      onChanged();
    });

  const unhide = (app: string) =>
    guarded(async () => {
      const list = await command(unhideApp(app));
      if (list) onChanged();
    });

  return (
    <div className="flex min-w-0 flex-col gap-3">
      {apps.length === 0 ? (
        <EmptyState variant="line" headline={h.empty} />
      ) : (
        <ul className="flex min-w-0 flex-col divide-y divide-hairline">
          {apps.map((app) => (
            <li key={app.wmClass} className="flex min-w-0 items-center gap-3 py-1">
              <span className="min-w-0 flex-1 truncate text-sm text-text" title={app.wmClass}>
                {app.label}
              </span>
              <PillButton
                variant="quiet"
                className="shrink-0"
                aria-label={fill(h.unhideLabel, { app: app.label })}
                disabled={busy}
                onClick={() => void unhide(app.wmClass)}
              >
                {h.unhide}
              </PillButton>
            </li>
          ))}
        </ul>
      )}
      <div className="flex flex-wrap items-center gap-3">
        <PillButton variant="secondary" disabled={busy} onClick={() => void choose()}>
          {h.choose}
        </PillButton>
        <p className="text-sm text-muted">{h.note}</p>
      </div>
    </div>
  );
}
