// What the options page stores in `storage.local` and the background reads.
// Nothing is sent until the profile has a name, is marked work and has a
// pairing token.

import type { StorageArea } from "./shim";

export const KEYS = ["profile", "work", "token"] as const;

/** Longest profile name the options page accepts. */
export const MAX_PROFILE_LEN = 64;

export interface Settings {
  profile: string;
  work: boolean;
  token: string | null;
}

/** A pairing token: 32 random bytes as 64 lowercase hex characters. */
export function isToken(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
}

export function newToken(crypto: Pick<Crypto, "getRandomValues">): string {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export async function loadSettings(storage: StorageArea): Promise<Settings> {
  const raw = await storage.get([...KEYS]);
  return {
    profile: typeof raw.profile === "string" ? raw.profile.trim() : "",
    work: raw.work === true,
    token: isToken(raw.token) ? raw.token : null,
  };
}

/** The profile may send: named, marked work, with a token. */
export function isActive(s: Settings | null): s is Settings & { token: string } {
  return s !== null && s.work && s.profile !== "" && s.token !== null;
}

/**
 * The stored pairing token, created on first use. `storage.local` has no
 * compare-and-set, so after writing it re-reads and keeps whatever is
 * stored: two first runs racing (two options pages) agree on one token.
 */
export async function ensureToken(
  storage: StorageArea,
  crypto: Pick<Crypto, "getRandomValues">,
): Promise<string> {
  const { token } = await storage.get(["token"]);
  if (isToken(token)) return token;
  await storage.set({ token: newToken(crypto) });
  const { token: stored } = await storage.get(["token"]);
  if (!isToken(stored)) throw new Error("worklens: the pairing token was not stored");
  return stored;
}
