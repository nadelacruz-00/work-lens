import { useCallback, useEffect, useRef, useState } from "react";
import { getSetup } from "../ipc/commands";
import type { PairingState, SetupBrowser, SetupState } from "../ipc/types";
import { useChecklistForced } from "../state/setupChecklist";
import { useOpenRouter } from "../state/openrouter";
import { usePairingState } from "../state/pairing";

/** The bus poll while the extension step is red (R22). */
export const EXTENSION_POLL_MS = 5000;

export interface Steps {
  key: boolean;
  extension: boolean;
  helper: boolean;
  /** Steps 4 and 5 show only when a browser is detected. */
  browsers: (SetupBrowser & { done: boolean })[];
  approve: boolean;
  allGreen: boolean;
}

export function computeSteps(setup: SetupState, keyVerified: boolean, helperPending: boolean): Steps {
  const browsers = setup.browsers.map((b) => ({ ...b, done: b.hostConnected && b.requested }));
  const key = keyVerified;
  const extension = setup.extension === "connected";
  const helper = !helperPending && setup.helper !== null && setup.browsers.every((b) => b.manifestInstalled);
  const approve = setup.approvedCount >= 1;
  const withBrowsers = browsers.length > 0;
  const allGreen = key && extension && helper && (!withBrowsers || (browsers.every((b) => b.done) && approve));
  return { key, extension, helper, browsers, approve, allGreen };
}

const newest = (a: PairingState | null, b: PairingState | null) => (a && b ? (b.version > a.version ? b : a) : (a ?? b));

export interface SetupModel {
  setup: SetupState | null;
  steps: Steps | null;
  /** The helper CLI hasn't answered yet: step 3 says "checking". */
  helperPending: boolean;
  pairing: PairingState | null;
  /** An action's fresh pairing lists (the `pairing` event also arrives). */
  onPairing: (state: PairingState) => void;
  /** Re-reads everything, the helper included. */
  reload: () => void;
  /** The checklist shows: a step is red, or Settings asked for it again. */
  open: boolean;
}

/**
 * The first-run state, read once for the session card and the Start notes.
 * The helper CLI runs on load, after a pairing change and after an install;
 * the 5 s extension poll never runs it.
 */
export function useSetup(): SetupModel {
  const live = usePairingState();
  const [acted, setActed] = useState<PairingState | null>(null);
  const pairing = newest(live, acted);
  const key = useOpenRouter().view;
  const forced = useChecklistForced();
  const [setup, setSetup] = useState<SetupState | null>(null);
  const [helperReady, setHelperReady] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const alive = useRef(true);
  // Newest wins: a response applies only if no later-started call has applied.
  const issued = useRef(0);
  const appliedAny = useRef(0);
  const appliedFull = useRef(0);
  const fullInFlight = useRef(0);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const quick = useCallback(() => {
    const seq = ++issued.current;
    getSetup(false)
      .then((s) => {
        if (!alive.current || seq < appliedAny.current) return;
        appliedAny.current = seq;
        // The helper's browsers (and their flags) come from a full read only.
        setSetup((prev) =>
          prev ? { ...prev, extension: s.extension, extensionNeed: s.extensionNeed, hasKey: s.hasKey, keyVerified: s.keyVerified, approvedCount: s.approvedCount } : s,
        );
      })
      .catch(() => {});
  }, []);

  const full = useCallback(() => {
    const seq = ++issued.current;
    fullInFlight.current += 1;
    getSetup(true)
      .then((s) => {
        if (!alive.current) return;
        const newer = seq >= appliedAny.current;
        if (newer) appliedAny.current = seq;
        if (seq >= appliedFull.current) {
          appliedFull.current = seq;
          setSetup((prev) => (prev && !newer ? { ...prev, helper: s.helper, browsers: s.browsers } : s));
          setHelperReady(true);
        }
      })
      .catch(() => {})
      .finally(() => {
        fullInFlight.current -= 1;
      });
  }, []);

  // The cheap read first so steps 1 and 2 never wait for the helper CLI.
  useEffect(quick, [quick, attempt]);
  const version = pairing?.version ?? 0;
  useEffect(full, [full, version, attempt]);

  // Poll while the extension is red, and to retry a read that failed.
  const polling = setup === null || setup.extension !== "connected" || !helperReady;
  useEffect(() => {
    if (!polling) return;
    const id = setInterval(() => {
      quick();
      if (!helperReady && fullInFlight.current === 0) full();
    }, EXTENSION_POLL_MS);
    return () => clearInterval(id);
  }, [polling, helperReady, quick, full]);

  const reload = useCallback(() => setAttempt((n) => n + 1), []);
  const steps = setup ? computeSteps(setup, key?.keyVerified ?? setup.keyVerified, !helperReady) : null;
  return {
    setup,
    steps,
    helperPending: !helperReady,
    pairing,
    onPairing: setActed,
    reload,
    open: steps !== null && (!steps.allGreen || forced),
  };
}
