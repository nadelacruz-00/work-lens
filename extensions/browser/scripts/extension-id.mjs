#!/usr/bin/env node
// Checks that EXTENSION_ID is the Chromium extension id of the public key
// in manifest.chromium.json (`key`). Prints the id; exits 1 on a mismatch.
//
// The id is the first 32 hex digits of sha256(DER SubjectPublicKeyInfo),
// each digit 0-f mapped to a-p; `key` is that DER in base64. Only the
// public key is committed (ruling S7): unpacked and zip installs need no
// private key. The private key was discarded when the id was made.
//
// To regenerate (new id: every installed Chromium extension and the
// installed native-host manifests' allowed_origins must then change):
//   d=$(mktemp -d) && cd "$d"
//   openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out key.pem
//   openssl pkey -in key.pem -pubout -outform DER -out pub.der
//   base64 -w0 pub.der                                   # -> manifest.chromium.json "key"
//   sha256sum pub.der | head -c32 | tr 0-9a-f a-p; echo  # -> EXTENSION_ID
//   shred -u key.pem    # or keep it outside the repo if CRX signing is ever needed
//   cd - && rm -rf "$d"
// then run `npm run check:id`.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

/** @param {string} key base64 DER SubjectPublicKeyInfo */
export function extensionIdFromKey(key) {
  const hex = createHash("sha256").update(Buffer.from(key, "base64")).digest("hex").slice(0, 32);
  return [...hex].map((d) => String.fromCharCode(97 + parseInt(d, 16))).join("");
}

/**
 * @param {string} root the extensions/browser directory
 * @param {{ key?: string }} [opts] a key to check instead of the manifest's
 * @returns {{ ok: boolean, id: string, message: string }}
 */
export function checkExtensionId(root, opts = {}) {
  const manifest = JSON.parse(readFileSync(join(root, "manifest.chromium.json"), "utf8"));
  const key = opts.key ?? manifest.key;
  if (typeof key !== "string" || key === "") {
    return { ok: false, id: "", message: "manifest.chromium.json has no key" };
  }
  const id = extensionIdFromKey(key);
  const recorded = readFileSync(join(root, "EXTENSION_ID"), "utf8").trim();
  return recorded === id
    ? { ok: true, id, message: `EXTENSION_ID ${id} matches the manifest key` }
    : { ok: false, id, message: `EXTENSION_ID is ${recorded} but the manifest key gives ${id}` };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const root = join(fileURLToPath(new URL(".", import.meta.url)), "..");
  const result = checkExtensionId(root);
  (result.ok ? console.log : console.error)(result.message);
  process.exit(result.ok ? 0 : 1);
}
