#!/usr/bin/env bash
# Bootstrap and run every WorkLens component on this Mac:
#   frontend build, CLI sidecar, browser helper and browser extension build,
#   then the Vite dev server and the desktop app.
#
# Usage: scripts/dev-up.sh [--no-browser] [--skip-build] [--open-browser]
#   --no-browser    don't build the browser extension or install the browser helper
#   --skip-build    skip npm ci / builds (just run)
#   --open-browser  open Firefox's about:debugging page to load the add-on
#
# This touches your real desktop: it writes the browser helper to
# ~/Library/Application Support/WorkLens/bin and native-messaging manifests,
# and runs the app against your login keychain.
#
# `cargo run` starts an unbundled binary, so macOS asks for Accessibility and
# Screen Recording on behalf of the terminal app: grant them to the terminal
# in System Settings > Privacy & Security. Set WORKLENS_DATA_DIR to keep a
# trial run away from your real data. Ctrl+C stops the app and the dev server.
set -euo pipefail

BROWSER=1 BUILD=1 OPEN_BROWSER=0
for arg in "$@"; do
  case "$arg" in
    --no-browser) BROWSER=0 ;;
    --skip-build) BUILD=0 ;;
    --open-browser) OPEN_BROWSER=1 ;;
    -h|--help) sed -n '2,18p' "$0"; exit 0 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

# Run from anywhere inside the repository.
ROOT="$(git rev-parse --show-toplevel 2>/dev/null)" || { echo "run this from inside the work-lens repository" >&2; exit 2; }
cd "$ROOT"
export PATH="$HOME/.cargo/bin:$PATH"
export COREPACK_ENABLE_DOWNLOAD_PROMPT=0
npm_() { corepack npm@10.9.2 "$@"; }
step() { printf '\n\033[1m==> %s\033[0m\n' "$*"; }

step "Checking tools"
rustc_minor=$(rustc --version | awk '{print $2}' | cut -d. -f2)
if [ "${rustc_minor:-0}" -lt 95 ]; then
  echo "rustc $(rustc --version) is too old (need 1.95+). Install rustup or add ~/.cargo/bin to PATH." >&2
  exit 1
fi
for t in corepack node zip; do
  command -v "$t" >/dev/null || { echo "missing: $t" >&2; exit 1; }
done
echo "rustc $(rustc --version | awk '{print $2}'), node $(node --version)"

if [ "$BUILD" = 1 ]; then
  step "Frontend (apps/desktop)"
  (cd apps/desktop && npm_ ci && npm_ run build)

  step "CLI sidecar for the desktop build"
  PROFILE=debug scripts/prepare-sidecar.sh

  step "CLI (release) for the browser helper and doctor"
  cargo build --release -p worklens-cli
fi

if [ "$BROWSER" = 1 ]; then
  if [ "$BUILD" = 1 ]; then
    step "Browser extension (extensions/browser)"
    (cd extensions/browser && npm_ ci && npm_ run build && ./pack.sh)
  fi
  step "Browser helper (native messaging host)"
  target/release/worklens browser-helper install
  target/release/worklens browser-helper status || true
  cat <<EOF
Load the browser extension (browsers don't allow scripts to do this):
  Firefox/Zen: about:debugging#/runtime/this-firefox -> Load Temporary Add-on ->
               $ROOT/extensions/browser/dist/firefox/manifest.json   (gone after the browser quits)
  Chromium:    chrome://extensions -> Developer mode -> Load unpacked ->
               $ROOT/extensions/browser/dist/chromium
Then in the add-on's options: name the profile, tick "This is my work profile",
and approve it in WorkLens -> Privacy.
EOF
  if [ "$OPEN_BROWSER" = 1 ] && [ -d /Applications/Firefox.app ]; then
    open -a Firefox 'about:debugging#/runtime/this-firefox'
  fi
fi

step "Health check"
target/release/worklens doctor || true

step "Starting the dev server and the desktop app (Ctrl+C to stop)"
(cd apps/desktop && npm_ run dev -- --strictPort) &
VITE_PID=$!
cleanup() { kill "$VITE_PID" 2>/dev/null || true; wait "$VITE_PID" 2>/dev/null || true; }
trap cleanup EXIT INT TERM
for _ in $(seq 1 60); do
  (exec 3<>/dev/tcp/127.0.0.1/1420) 2>/dev/null && break
  sleep 0.5
done
cargo run -p worklens-desktop
