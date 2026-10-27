#!/usr/bin/env bash
# Scripted checks for the sidecar wiring: tauri.conf.json externalBin, the
# prepare-sidecar.sh triple detection, and the gitignored binaries dir.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
conf="$root/apps/desktop/src-tauri/tauri.conf.json"
fail() { echo "FAIL: $*" >&2; exit 1; }

# externalBin must name exactly binaries/worklens (the CLI binary name that helper.rs resolves beside current_exe).
grep -q '"externalBin": *\[ *"binaries/worklens" *\]' "$conf" || fail "tauri.conf.json externalBin is not [\"binaries/worklens\"]"

if ! command -v rustc >/dev/null 2>&1; then
    echo "test-sidecar-config: rustc not found on PATH; install the Rust toolchain first" >&2
    exit 1
fi

# Triple detection: explicit override wins, host default matches rustc.
[ "$(WORKLENS_TARGET=aarch64-unknown-linux-gnu "$root/scripts/prepare-sidecar.sh" --print-triple)" = aarch64-unknown-linux-gnu ] || fail "override not honoured"
host="$(rustc -vV | sed -n 's/^host: //p')"
[ "$("$root/scripts/prepare-sidecar.sh" --print-triple)" = "$host" ] || fail "host triple mismatch"
[ "$("$root/scripts/prepare-sidecar.sh" --print-triple x86_64-unknown-linux-gnu)" = x86_64-unknown-linux-gnu ] || fail "arg not honoured"

# Binaries dir is gitignored.
git -C "$root" check-ignore -q apps/desktop/src-tauri/binaries/worklens-x86_64-unknown-linux-gnu || fail "binaries dir not gitignored"
echo "sidecar config OK"
