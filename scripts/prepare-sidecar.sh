#!/usr/bin/env bash
# Builds the `worklens` CLI (the native host and EOD tools) for a target and
# copies it to apps/desktop/src-tauri/binaries/worklens-<target-triple>, where
# Tauri's bundle.externalBin picks it up. Run before `tauri build`.
#
#   scripts/prepare-sidecar.sh [target-triple]     build and copy
#   scripts/prepare-sidecar.sh --print-triple [t]  print the triple and exit
#
# Triple: argument, else $WORKLENS_TARGET, else the rustc host.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

print_only=0
if [ "${1:-}" = "--print-triple" ]; then
    print_only=1
    shift
fi

triple="${1:-${WORKLENS_TARGET:-}}"
if [ -z "$triple" ]; then
    triple="$(rustc -vV | sed -n 's/^host: //p')"
fi
if [ -z "$triple" ]; then
    echo "prepare-sidecar: cannot determine the target triple" >&2
    exit 1
fi
if [ "$print_only" = 1 ]; then
    echo "$triple"
    exit 0
fi

ext=""
case "$triple" in *windows*) ext=".exe" ;; esac

cd "$root"
cargo build --release --locked -p worklens-cli --target "$triple"

target_dir="${CARGO_TARGET_DIR:-$root/target}"
src="$target_dir/$triple/release/worklens$ext"
dest_dir="$root/apps/desktop/src-tauri/binaries"
dest="$dest_dir/worklens-$triple$ext"

mkdir -p "$dest_dir"
cp "$src" "$dest"
chmod +x "$dest"
echo "prepare-sidecar: $dest"
