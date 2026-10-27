import { useState } from "react";
import { Badge } from "../components/primitives/Badge";
import { PillButton } from "../components/primitives/PillButton";
import { StatusDot, type DotTone } from "../components/primitives/StatusDot";
import { copy } from "../copy";
import { fill } from "../format";
import { installBrowserHelper } from "../ipc/commands";
import type { HelperStatus, PairingState } from "../ipc/types";
import { useCommand } from "../notices/NoticeHost";

export type StripState = "checking" | "not_installed" | "not_connected" | "pairing_failed" | "connected";

/**
 * Loading: checking. No helper (the CLI missing) or every browser's manifest missing: not
 * installed. Installed but no host connected: not connected. A profile
 * reporting from another browser than it paired from: pairing failed.
 */
export function stripState(helper: HelperStatus | null | undefined, pairing: PairingState): StripState {
  if (helper === undefined) return "checking";
  if (!helper || helper.browsers.every((b) => b.state === "missing")) return "not_installed";
  if (pairing.connectedBrowsers.length === 0) return "not_connected";
  if (pairing.wrongBrowser.length > 0) return "pairing_failed";
  return "connected";
}

const TONE: Record<StripState, DotTone | null> = {
  checking: null,
  not_installed: "marigold",
  not_connected: "marigold",
  pairing_failed: "coral",
  connected: "sage",
};

/** The helper and pairing status strip: the state, its one action and the pending-profile badge. */
export function HelperStrip({
  helper,
  pairing,
  onHelper,
}: {
  /** `undefined` while its status loads. */
  helper: HelperStatus | null | undefined;
  pairing: PairingState;
  onHelper: (status: HelperStatus) => void;
}) {
  const h = copy.privacy.helper;
  const command = useCommand();
  const [busy, setBusy] = useState(false);
  const state = stripState(helper, pairing);

  const install = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const status = await command(installBrowserHelper());
      if (status) onHelper(status);
    } finally {
      setBusy(false);
    }
  };

  const outdated = helper?.browsers.some((b) => b.state === "outdated") ?? false;
  const offer = state === "not_installed" || state === "not_connected" || (state !== "checking" && outdated);
  const tone = TONE[state];
  const text = {
    checking: h.checking,
    not_installed: h.notInstalled,
    not_connected: h.notConnected,
    pairing_failed: h.pairingFailed,
    connected: fill(h.connected, { browsers: pairing.connectedBrowsers.join(", ") }),
  }[state];

  return (
    <div className="flex min-w-0 flex-wrap items-center gap-3">
      {tone ? <StatusDot tone={tone} pulse={false} /> : <span aria-hidden="true" className="inline-block size-2.5 rounded-full bg-hairline" />}
      <div className="flex min-w-0 flex-1 flex-col">
        <p className="truncate text-sm font-semibold text-text">{text}</p>
        {state === "pairing_failed" && <p className="text-sm text-muted">{h.pairingFailedHelp}</p>}
      </div>
      {pairing.pending.length > 0 && <Badge count={pairing.pending.length} />}
      {offer && (
        <PillButton variant="secondary" disabled={busy} onClick={() => void install()}>
          {outdated && state !== "not_installed" ? h.update : h.install}
        </PillButton>
      )}
    </div>
  );
}
