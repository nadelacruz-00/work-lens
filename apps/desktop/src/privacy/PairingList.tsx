import { EmptyState } from "../components/EmptyState";
import { useId, useState } from "react";
import { copy } from "../copy";
import { fill } from "../format";
import { approveProfile, ignoreProfile, revokeProfile } from "../ipc/commands";
import type { PairingState, ProfileView } from "../ipc/types";
import { useCommand, useModal, useToast } from "../notices/NoticeHost";
import { PairingRow } from "./PairingRow";

/**
 * "Profiles asking to pair" (Approve inline), the paired profiles (Revoke
 * asks first) and a collapsed list of ignored ones. Every action hands the
 * new lists to `onPairing` (Rust also emits them as a `pairing` event).
 */
export function PairingList({
  pairing,
  onPairing,
}: {
  pairing: PairingState;
  onPairing: (state: PairingState) => void;
}) {
  const p = copy.privacy.profiles;
  const command = useCommand();
  const toast = useToast();
  const modal = useModal();
  const [busy, setBusy] = useState(false);
  const [showIgnored, setShowIgnored] = useState(false);
  const ignoredId = useId();

  const run = async (action: () => Promise<PairingState>, done?: () => void) => {
    if (busy) return;
    setBusy(true);
    try {
      const state = await command(action());
      if (state) {
        onPairing(state);
        done?.();
      }
    } finally {
      setBusy(false);
    }
  };

  const approve = (profile: ProfileView) =>
    void run(
      () => approveProfile(profile.id),
      () => toast.push(fill(p.approvedToast, { profile: profile.name })),
    );

  const revoke = async (profile: ProfileView) => {
    const yes = await modal.confirm({
      title: fill(p.revokeModal.title, { profile: profile.name }),
      body: p.revokeModal.body,
      confirmLabel: p.revokeModal.confirm,
      cancelLabel: p.revokeModal.cancel,
      tone: "coral",
    });
    if (yes) await run(() => revokeProfile(profile.id));
  };

  const superseded = (profile: ProfileView): string | null => {
    if (profile.supersedes === null) return null;
    return pairing.approved.find((a) => a.id === profile.supersedes)?.name ?? profile.name;
  };

  const { pending, approved, ignored } = pairing;
  if (pending.length === 0 && approved.length === 0 && ignored.length === 0) {
    return <EmptyState variant="line" headline={p.empty} />;
  }

  return (
    <div className="flex min-w-0 flex-col gap-4">
      {pending.length > 0 && (
        <section className="flex min-w-0 flex-col gap-1">
          <h3 className="text-sm font-semibold text-text">{p.asking}</h3>
          <ul aria-label={p.asking} className="flex min-w-0 flex-col divide-y divide-hairline">
            {pending.map((profile) => (
              <PairingRow
                key={profile.id}
                profile={profile}
                kind="pending"
                supersededName={superseded(profile)}
                busy={busy}
                onApprove={() => approve(profile)}
                onIgnore={() => void run(() => ignoreProfile(profile.id))}
              />
            ))}
          </ul>
        </section>
      )}
      {approved.length > 0 && (
        <section className="flex min-w-0 flex-col gap-1">
          <h3 className="text-sm font-semibold text-text">{p.approved}</h3>
          <ul aria-label={p.approved} className="flex min-w-0 flex-col divide-y divide-hairline">
            {approved.map((profile) => (
              <PairingRow
                key={profile.id}
                profile={profile}
                kind="approved"
                busy={busy}
                onRevoke={() => void revoke(profile)}
              />
            ))}
          </ul>
        </section>
      )}
      {ignored.length > 0 && (
        <section className="flex min-w-0 flex-col gap-1">
          <button
            type="button"
            aria-expanded={showIgnored}
            aria-controls={ignoredId}
            onClick={() => setShowIgnored((v) => !v)}
            className="wl-focus self-start rounded-input text-sm font-semibold text-accent-ink"
          >
            {fill(p.ignored, { n: ignored.length })}
          </button>
          {showIgnored && (
            <ul id={ignoredId} className="flex min-w-0 flex-col divide-y divide-hairline">
              {ignored.map((profile) => (
                <PairingRow
                  key={profile.id}
                  profile={profile}
                  kind="ignored"
                  supersededName={superseded(profile)}
                  busy={busy}
                  onApprove={() => approve(profile)}
                />
              ))}
            </ul>
          )}
        </section>
      )}
    </div>
  );
}
