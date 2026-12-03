import { useState, type ReactNode } from "react";
import { PillButton } from "../components/primitives/PillButton";
import { StatusDot } from "../components/primitives/StatusDot";
import { copy } from "../copy";
import { fill } from "../format";
import { approveProfile, ignoreProfile, installBrowserHelper, openLink } from "../ipc/commands";
import type { PairingState, ProfileView, SetupState } from "../ipc/types";
import { useNav } from "../layout/nav";
import { extensionTooOldText } from "../notices/conditions";
import { useCommand, useToast } from "../notices/NoticeHost";
import { hideSetupChecklist, useChecklistForced } from "../state/setupChecklist";
import { PairingRow } from "../privacy/PairingRow";
import type { SetupModel } from "./useSetup";

const c = copy.live.setup;

export const APPROVE_STEP_ID = "setup-approve";

const browserName = (family: string): string =>
  Object.hasOwn(copy.settings.helper.browsers, family)
    ? copy.settings.helper.browsers[family as keyof typeof copy.settings.helper.browsers]
    : family;

/** The extension step's own line: the install hint only while it is missing. */
function extensionLine(state: SetupState["extension"], need: number | null): string | undefined {
  switch (state) {
    case "missing":
      return c.extensionHint;
    case "too_old":
      return extensionTooOldText(need);
    case "not_paired":
      return copy.notices.conditions.extension.not_paired;
    case "unsupported":
      return copy.live.session.degradedStart;
    default:
      return undefined;
  }
}

function Step({ id, done, title, hint, children }: { id?: string; done: boolean; title: string; hint?: string; children?: ReactNode }) {
  return (
    <li data-testid={id} data-done={done} className="flex min-w-0 flex-col gap-1 py-2">
      <div className="flex min-w-0 items-center gap-3">
        <StatusDot tone={done ? "sage" : "marigold"} pulse={false} className="shrink-0" />
        <span className="min-w-0 flex-1 truncate text-sm font-semibold text-text" title={title}>
          {title}
        </span>
        <span className="sr-only">{done ? c.done : c.todo}</span>
        {children}
      </div>
      {hint && !done && <p className="text-sm text-muted">{hint}</p>}
    </li>
  );
}

/**
 * The first-run checklist, in the session card until every visible step is
 * green; it then collapses to "Setup complete" until Settings asks for it again.
 */
export function FirstRun({ model }: { model: SetupModel }) {
  const { setup, steps, helperPending, pairing, onPairing, reload, open } = model;
  const command = useCommand();
  const toast = useToast();
  const { openSettings, go } = useNav();
  const forced = useChecklistForced();
  const [busy, setBusy] = useState(false);
  if (!setup || !steps) return null;
  if (!open) {
    return (
      <p role="status" className="text-sm text-sage-ink">
        {c.complete}
      </p>
    );
  }

  const guard = async (action: () => Promise<unknown>) => {
    if (busy) return;
    setBusy(true);
    try {
      await action();
    } finally {
      setBusy(false);
    }
  };
  const install = () =>
    guard(async () => {
      if (await command(installBrowserHelper())) reload();
    });
  const decide = (run: () => Promise<PairingState>, done?: string) =>
    guard(async () => {
      const state = await command(run());
      if (state) {
        onPairing(state);
        if (done) toast.push(done);
      }
    });
  const superseded = (profile: ProfileView): string | null => {
    if (profile.supersedes === null || !pairing) return null;
    return pairing.approved.find((a) => a.id === profile.supersedes)?.name ?? profile.name;
  };
  const pending = pairing?.pending ?? [];
  const helperLine = helperPending
    ? copy.settings.helper.checking
    : setup.helper === null
      ? c.helperUnavailable
      : setup.browsers.length === 0
        ? c.noBrowser
        : undefined;

  return (
    <section aria-label={c.title} className="flex min-w-0 flex-col gap-1 border-t border-hairline pt-3">
      <div className="flex items-center justify-between gap-3">
        <h3 className="text-sm font-semibold text-text">{c.title}</h3>
        {steps.allGreen && forced && (
          <PillButton variant="quiet" className="h-8 px-3" onClick={hideSetupChecklist}>
            {c.hide}
          </PillButton>
        )}
      </div>
      <ul aria-label={c.title} className="flex min-w-0 flex-col divide-y divide-hairline">
        <Step id="step-key" done={steps.key} title={c.key}>
          {!steps.key && (
            <PillButton variant="secondary" className="h-8 shrink-0 px-3" onClick={() => openSettings("openrouter")}>
              {c.addKey}
            </PillButton>
          )}
        </Step>
        <Step id="step-extension" done={steps.extension} title={c.extension} hint={extensionLine(setup.extension, setup.extensionNeed)}>
          {(setup.extension === "missing" || setup.extension === "not_paired") && (
            <PillButton variant="secondary" className="h-8 shrink-0 px-3" onClick={() => void command(openLink("privacy_settings"))}>
              {c.download}
            </PillButton>
          )}
        </Step>
        <Step id="step-helper" done={steps.helper} title={c.helper} hint={helperLine}>
          {!steps.helper && !helperPending && (
            <PillButton variant="secondary" className="h-8 shrink-0 px-3" disabled={busy} onClick={() => void install()}>
              {c.installHelper}
            </PillButton>
          )}
        </Step>
        {steps.browsers.map((b) => (
          <Step
            key={b.family}
            id={`step-profile-${b.family}`}
            done={b.done}
            title={fill(c.profile, { browser: browserName(b.family) })}
            hint={fill(c.profileHint, { browser: browserName(b.family) })}
          />
        ))}
        {steps.browsers.length > 0 && (
          <li id={APPROVE_STEP_ID} data-testid="step-approve" data-done={steps.approve} className="flex min-w-0 flex-col py-2">
            <div className="flex min-w-0 items-center gap-3">
              <StatusDot tone={steps.approve ? "sage" : "marigold"} pulse={false} className="shrink-0" />
              <span className="min-w-0 flex-1 truncate text-sm font-semibold text-text">{c.approve}</span>
              <span className="sr-only">{steps.approve ? c.done : c.todo}</span>
            </div>
            {pending.length > 0 ? (
              <ul className="flex min-w-0 flex-col divide-y divide-hairline">
                {pending.map((profile) => (
                  <PairingRow
                    key={profile.id}
                    profile={profile}
                    kind="pending"
                    supersededName={superseded(profile)}
                    busy={busy}
                    onApprove={() => void decide(() => approveProfile(profile.id), fill(copy.privacy.profiles.approvedToast, { profile: profile.name }))}
                    onIgnore={() => void decide(() => ignoreProfile(profile.id))}
                  />
                ))}
              </ul>
            ) : (
              !steps.approve &&
              ((pairing?.ignored.length ?? 0) > 0 ? (
                <div className="flex flex-wrap items-center gap-2 text-sm text-text">
                  <span>{c.ignoredOnly}</span>
                  <PillButton variant="quiet" className="h-8 px-3" onClick={() => go("privacy", "privacy-profiles")}>
                    {c.openPrivacy}
                  </PillButton>
                </div>
              ) : (
                <p className="text-sm text-muted">{c.waiting}</p>
              ))
            )}
          </li>
        )}
      </ul>
    </section>
  );
}
