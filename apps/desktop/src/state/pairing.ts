import { getPairingState } from "../ipc/commands";
import type { PairingState } from "../ipc/types";
import { useLatest } from "./latest";

const byVersion = (s: PairingState) => s.version;

/** The pairing lists, kept current by `pairing` events (the higher `version` wins). */
export function usePairingState(): PairingState | null {
  return useLatest("pairing", getPairingState, byVersion);
}
