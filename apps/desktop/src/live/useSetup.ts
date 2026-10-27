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

export function computeSteps(setup: SetupState, keyVerified: boolean): Steps {
  const browsers = setup.browsers.map((b) => ({ ...b, done: b.hostConnected && b.requested }));
  const key = keyVerified;
  const extension = setup.extension === "connected";
  const helper = setup.helper !== null && setup.browsers.every((b) => b.manifestInstalled);
  const approve = setup.approvedCount >= 1;
  const withBrowsers = browsers.length > 0;
  const allGreen =
    key && extension && helper && (!withBrowsers || (browsers.every((b) => b.done) && approve));
  return { key, extension, helper, browsers, approve, allGreen };
}

const newest = (a: PairingState | null, b: PairingState | null) => (a && b ? (b.version > a.version ? b : a) : (a ?? b));

export interface SetupModel {
  setup: SetupState | null;
  steps: Steps | null;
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
  const [attempt, setAttempt] = useState(0);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const version = pairing?.version ?? 0;
  useEffect(() => {
    getSetup(true)
      .then((s) => alive.current && setSetup(s))
      .catch(() => {});
  }, [version, attempt]);

  const red = setup !== null && setup.extension !== "connected";
  useEffect(() => {
    if (!red) return;
    const id = setInterval(() => {
      getSetup(false)
        .then(
          (s) =>
            alive.current &&
            setSetup((prev) =>
              prev ? { ...prev, extension: s.extension, hasKey: s.hasKey, keyVerified: s.keyVerified, approvedCount: s.approvedCount } : prev,
            ),
        )
        .catch(() => {});
    }, EXTENSION_POLL_MS);
    return () => clearInterval(id);
  }, [red]);

  const reload = useCallback(() => setAttempt((n) => n + 1), []);
  const steps = setup ? computeSteps(setup, key?.keyVerified ?? setup.keyVerified) : null;
  return { setup, steps, pairing, onPairing: setActed, reload, open: steps !== null && (!steps.allGreen || forced) };
}
