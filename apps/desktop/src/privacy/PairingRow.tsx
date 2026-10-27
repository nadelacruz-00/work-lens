import { useId } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { StatusDot } from "../components/primitives/StatusDot";
import { copy } from "../copy";
import { dayMonthTime, fill } from "../format";
import type { ProfileView } from "../ipc/types";

export type PairingRowKind = "pending" | "approved" | "ignored";

/**
 * One browser profile: browser · profile · first seen, then its actions.
 * Names come from the extension and are rendered as text only, each
 * ellipsised on one line. A pending row that would replace an approved
 * profile says so before Approve; an unsupported browser can't be approved.
 */
export function PairingRow({
  profile,
  kind,
  supersededName,
  busy,
  onApprove,
  onIgnore,
  onRevoke,
}: {
  profile: ProfileView;
  kind: PairingRowKind;
  /** The approved profile's name when approving this one replaces it. */
  supersededName?: string | null;
  busy: boolean;
  onApprove?: () => void;
  onIgnore?: () => void;
  onRevoke?: () => void;
}) {
  const p = copy.privacy.profiles;
  const label = { profile: profile.name };
  const canApprove = kind !== "approved";
  const replaces = canApprove && supersededName != null;
  const unsupported = canApprove && !profile.supported;
  const id = useId();
  const describedBy = [unsupported ? `${id}-unsupported` : null, replaces ? `${id}-replaces` : null]
    .filter(Boolean)
    .join(" ");
  return (
    <li className="flex min-w-0 flex-col gap-1 py-2">
      <div className="flex min-w-0 items-center gap-3">
        {kind === "approved" && <StatusDot tone="sage" pulse={false} className="shrink-0" />}
        <span className="min-w-0 max-w-[30%] truncate text-sm text-muted" title={profile.browser}>
          {profile.browser}
        </span>
        <span aria-hidden="true" className="shrink-0 text-sm text-muted">
          {p.separator}
        </span>
        <span className="min-w-0 flex-1 truncate text-sm font-semibold text-text" title={profile.name}>
          {profile.name}
        </span>
        <span className="shrink-0 font-mono text-xs text-muted" title={fill(p.firstSeen, { time: dayMonthTime(profile.firstSeenMs) })}>
          {dayMonthTime(profile.firstSeenMs)}
        </span>
        {kind === "approved" ? (
          <>
            <span className="shrink-0 text-xs text-muted" title={p.renameTitle}>
              {p.rename}
            </span>
            <PillButton
              variant="quiet"
              className="shrink-0"
              aria-label={fill(p.revokeLabel, label)}
              disabled={busy}
              onClick={onRevoke}
            >
              {p.revoke}
            </PillButton>
          </>
        ) : (
          <>
            <PillButton
              variant="primary"
              className="shrink-0"
              aria-label={fill(p.approveLabel, label)}
              aria-describedby={describedBy || undefined}
              disabled={busy || !profile.supported}
              onClick={onApprove}
            >
              {p.approve}
            </PillButton>
            {kind === "pending" && (
              <PillButton
                variant="quiet"
                className="shrink-0"
                aria-label={fill(p.ignoreLabel, label)}
                disabled={busy}
                onClick={onIgnore}
              >
                {p.ignore}
              </PillButton>
            )}
          </>
        )}
      </div>
      {unsupported && (
        <p id={`${id}-unsupported`} className="truncate text-sm text-coral-ink" title={fill(p.unsupported, { browser: profile.browser })}>
          {fill(p.unsupported, { browser: profile.browser })}
        </p>
      )}
      {replaces && (
        <p id={`${id}-replaces`} className="truncate text-sm text-text">
          {fill(p.supersedes, { name: supersededName ?? "", browser: profile.browser })}
        </p>
      )}
    </li>
  );
}
