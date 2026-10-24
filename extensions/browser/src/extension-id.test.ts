import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { checkExtensionId, extensionIdFromKey } from "../scripts/extension-id.mjs";

const root = join(import.meta.dirname, "..");

// An unrelated public key and its id, derived with openssl:
//   openssl pkey -pubout -outform DER | sha256sum | head -c32 | tr 0-9a-f a-p
// (its private key was discarded; it only checks the derivation).
const VECTOR_KEY =
  "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA0cSDjgBV4gXGRnGtWsh5qJx9AomN56ljVyegr/k03Rgw2xoG6gFZouDoMDFaLXWAcyPWqkV9zeyFqEUldzGpNzQuA6pKZz3UJUQ64D7UDIiECiyHwglBKxpyjGuLDqt1ijvG3Mzr3p3Yc+77fwmo7ZId9EcqHR3Fy2gXPNLMvXbeb2FAtp45CKnz1M+7nmPFdIkv5gm6vh0XHANwyTqI/jUMD/YI5+MA+fpm4nB2kfypOPSY+3qQP+ocRb7uVk7tKsUyBajtNio8/w+2fwxrpoZzJaOAPVQg/M/ychnC5fjk6XNIkDA3gj+e4kCEnWL5ueWMfb+lPccAOO0H/fFbPwIDAQAB";
const VECTOR_ID = "jlcgfbghfilnknfpiefpoimedoepcdpk";

describe("the Chromium extension id", () => {
  it("is the first 32 hex digits of sha256(public key DER), mapped 0-f to a-p", () => {
    expect(extensionIdFromKey(VECTOR_KEY)).toBe(VECTOR_ID);
  });

  it("in EXTENSION_ID matches the key committed in manifest.chromium.json", () => {
    const result = checkExtensionId(root);
    expect(result.ok, result.message).toBe(true);
    expect(result.id).toMatch(/^[a-p]{32}$/);
  });

  it("is checked by the script's command line", () => {
    const run = spawnSync(process.execPath, [join(root, "scripts/extension-id.mjs")], { encoding: "utf8" });
    expect(run.status, run.stderr).toBe(0);
    expect(run.stdout).toContain(checkExtensionId(root).id);
  });

  it("reports a mismatch", () => {
    expect(checkExtensionId(root, { key: VECTOR_KEY }).ok).toBe(false);
  });
});
