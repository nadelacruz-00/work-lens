import { useCallback, useEffect, useState, type ReactNode } from "react";
import { SurfaceCard } from "../components/primitives/SurfaceCard";
import { copy } from "../copy";
import { getHelperStatus, getPrivacy } from "../ipc/commands";
import type { HelperStatus, PairingState, PrivacyView } from "../ipc/types";
import { useNav } from "../layout/nav";
import { useCommand } from "../notices/NoticeHost";
import { HelperStrip } from "../privacy/HelperStrip";
import { HiddenApps } from "../privacy/HiddenApps";
import { NeverInclude } from "../privacy/NeverInclude";
import { PairingList } from "../privacy/PairingList";
import { RulesEditor } from "../privacy/RulesEditor";
import { usePairingState } from "../state/pairing";

/** The newest of the pairing lists seen (load, `pairing` events, action results). */
function newest(...states: (PairingState | null | undefined)[]): PairingState | null {
  return states.reduce<PairingState | null>(
    (best, s) => (s && (!best || s.version > best.version) ? s : best),
    null,
  );
}

function Section({ id, title, children }: { id: string; title?: string; children: ReactNode }) {
  return (
    <div id={id} className="min-w-0 scroll-mt-4">
      <SurfaceCard title={title}>{children}</SurfaceCard>
    </div>
  );
}

/**
 * Privacy & Browser Rules, in rank order: the helper and pairing strip,
 * browser profiles, hidden apps and the picker, project rules, and the
 * "never include" instructions. Opened at an anchor (a feed chip's link),
 * it scrolls there once loaded.
 */
export function Privacy() {
  const command = useCommand();
  const { anchor } = useNav();
  const live = usePairingState();
  const [view, setView] = useState<PrivacyView | null>(null);
  const [acted, setActed] = useState<PairingState | null>(null);
  const [helper, setHelper] = useState<HelperStatus | null | undefined>(undefined);

  const load = useCallback(() => {
    void command(getPrivacy()).then((v) => {
      if (v) setView(v);
    });
  }, [command]);
  useEffect(load, [load]);
  // On its own, once: a slow or hung CLI never holds the other sections.
  useEffect(() => {
    let active = true;
    void command(getHelperStatus()).then((h) => {
      if (active) setHelper(h === undefined ? null : h);
    });
    return () => {
      active = false;
    };
  }, [command]);

  const loaded = view !== null;
  useEffect(() => {
    if (!loaded || !anchor?.startsWith("privacy-")) return;
    document.getElementById(anchor)?.scrollIntoView?.({ block: "start" });
  }, [loaded, anchor]);

  const heading = <h1 className="sr-only">{copy.shell.views.privacy}</h1>;
  const pairing = newest(view?.pairing, live, acted);
  if (!view || !pairing) return heading;

  return (
    <div className="flex min-w-0 max-w-[960px] flex-col gap-4">
      {heading}
      <Section id="privacy-helper">
        <HelperStrip helper={helper} pairing={pairing} onHelper={setHelper} />
      </Section>
      <Section id="privacy-profiles" title={copy.privacy.profiles.title}>
        <PairingList pairing={pairing} onPairing={setActed} />
      </Section>
      <Section id="privacy-hidden-apps" title={copy.privacy.hidden.title}>
        <HiddenApps apps={view.hiddenApps} onChanged={load} />
      </Section>
      <Section id="privacy-rules" title={copy.privacy.rules.title}>
        <RulesEditor rules={view.rules} projects={view.projects} onChanged={load} />
      </Section>
      <Section id="privacy-never-include" title={copy.privacy.neverInclude.title}>
        <NeverInclude lines={view.neverInclude} />
      </Section>
    </div>
  );
}
