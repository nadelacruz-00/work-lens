#!/usr/bin/env bash
# Runs the automated part of docs/probes/macos-manual.md on this Mac.
#
#   scripts/macos-e2e.sh [--skip-build]
#
# It builds and tests everything, bundles an ad-hoc signed WorkLens.app (no
# Apple account), then checks the platform backend through `worklens probe
# capture` and the app itself through its database, its logs and System
# Events. The app runs against a temporary data directory, never your real
# one. It switches apps on screen and types shortcuts into WorkLens, so do
# not use the Mac while it runs (about 5 minutes after the build).
#
# You must grant, once, when the script asks:
#   - Terminal (or your terminal app): Accessibility and Screen Recording.
#     The probe and the osascript steps run as Terminal.
#   - WorkLens.app: Accessibility (and Screen Recording for the app checks).
#
# Results: a table on stdout and in $OUT/results.md, with the logs and
# frames next to it. Steps that need a person are listed as `manual`.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
SKIP_BUILD=0
for a in "$@"; do
  case "$a" in
    --skip-build) SKIP_BUILD=1 ;;
    *) echo "usage: $0 [--skip-build]" >&2; exit 2 ;;
  esac
done

OUT="$(mktemp -d "${TMPDIR:-/tmp}/worklens-e2e.XXXXXX")"
DATA="$OUT/data"
RUN="$OUT/run"
mkdir -p "$DATA" "$RUN"
RESULTS="$OUT/results.md"
printf '| Step | Result | Notes |\n| --- | --- | --- |\n' > "$RESULTS"
FAILS=0

say() { printf '\n== %s\n' "$*"; }
record() { # step result notes
  printf '| %s | %s | %s |\n' "$1" "$2" "$3" >> "$RESULTS"
  printf '  [%s] %s: %s\n' "$2" "$1" "$3"
  [ "$2" = fail ] && FAILS=$((FAILS + 1))
  return 0
}
check() { # step notes command...
  local step="$1" notes="$2"; shift 2
  if "$@" >> "$OUT/commands.log" 2>&1; then record "$step" pass "$notes"; else record "$step" fail "$notes (see commands.log)"; fi
}
ask() { printf '\n>> %s\n   Press Enter when done. ' "$*"; read -r _; }
osa() { osascript -e "$@" 2>>"$OUT/osascript.log"; }

# --- Preflight -------------------------------------------------------------
say "Preflight"
[ "$(uname -s)" = Darwin ] || { echo "macOS only" >&2; exit 2; }
major="$(sw_vers -productVersion | cut -d. -f1)"
[ "$major" -ge 14 ] || { echo "macOS 14 or later is needed (found $(sw_vers -productVersion))" >&2; exit 2; }
[ "$(uname -m)" = arm64 ] || echo "warning: not Apple silicon; the app is built for this machine anyway"
for tool in cargo npm sqlite3 osascript; do
  command -v "$tool" >/dev/null || { echo "missing: $tool" >&2; exit 2; }
done
echo "output: $OUT"

# --- Steps 1-6: build and tests -------------------------------------------
if [ "$SKIP_BUILD" = 0 ]; then
  say "Steps 1-6: build and tests"
  check "2 frontend" "npm ci, build, test" bash -c 'cd apps/desktop && npm ci && npm run build && npm test'
  check "3 sidecar (debug)" "prepare-sidecar" env PROFILE=debug scripts/prepare-sidecar.sh
  check "4 cargo test" "workspace" cargo test --workspace --no-fail-fast
  check "5 cargo clippy" "-D warnings" cargo clippy --workspace --all-targets -- -D warnings
  check "6a sidecar (release)" "prepare-sidecar" scripts/prepare-sidecar.sh
  check "6b bundle" "ad-hoc signed WorkLens.app" env APPLE_SIGNING_IDENTITY=- bash -c 'cd apps/desktop && npm run tauri -- build --bundles app'
fi
APP="$(find "$ROOT/target/release/bundle/macos" -maxdepth 1 -name '*.app' 2>/dev/null | head -n1)"
if [ -z "$APP" ]; then
  record "6b bundle" fail "no WorkLens.app under target/release/bundle/macos"
  cat "$RESULTS"; exit 1
fi
CLI="$APP/Contents/MacOS/worklens"
BIN="$APP/Contents/MacOS/worklens-desktop"
check "6c signature" "codesign --verify" codesign --verify --deep --strict "$APP"

# --- Terminal permissions (probe and osascript run as Terminal) -------------
say "Permissions for Terminal"
doctor="$("$CLI" doctor --offline 2>&1)"
echo "$doctor" | sed 's/^/  /'
if ! echo "$doctor" | grep -q '^ok accessibility' || ! echo "$doctor" | grep -q '^ok screen-recording'; then
  open "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
  ask "Turn on your terminal app under Accessibility AND under Screen Recording (System Settings > Privacy & Security). Quit and reopen the terminal if macOS asks, then run this script again with --skip-build."
  doctor="$("$CLI" doctor --offline 2>&1)"
fi
echo "$doctor" | grep -q '^ok accessibility' && record "11 doctor accessibility" pass "terminal" || record "11 doctor accessibility" fail "terminal has no Accessibility"
echo "$doctor" | grep -q '^ok screen-recording' && record "11 doctor screen-recording" pass "terminal" || record "11 doctor screen-recording" fail "terminal has no Screen Recording"

# --- Steps 13, 14, 17: backend through the probe ---------------------------
say "Steps 13, 14, 17: focus and capture through worklens probe capture (40 s)"
"$CLI" probe capture --duration-ms 40000 --interval-ms 5000 --print-events --out "$OUT/frames" \
  > "$OUT/probe.out" 2> "$OUT/probe.err" &
probe=$!
sleep 3
for app in TextEdit Calculator Finder TextEdit; do
  open -a "$app"; sleep 4
done
osa 'tell application "TextEdit" to make new document' >/dev/null; sleep 4   # a title change
osa 'tell application "Calculator" to activate'; sleep 4
wait "$probe"; probe_status=$?
cp "$OUT/probe.out" "$OUT/probe.txt" 2>/dev/null
visible="$(grep -c '^event Focus hidden=false' "$OUT/probe.out" || true)"
frames="$(sed -n 's/^frames=\([0-9]*\).*/\1/p' "$OUT/probe.out" | tail -n1)"
errors="$(sed -n 's/.* errors=\([0-9]*\).*/\1/p' "$OUT/probe.out" | tail -n1)"
[ "$probe_status" = 0 ] && record "13a probe exit" pass "exit 0" || record "13a probe exit" fail "exit $probe_status, see probe.err"
[ "${visible:-0}" -ge 5 ] && record "13b focus events" pass "$visible visible focus events" || record "13b focus events" fail "only ${visible:-0} visible focus events (expected 5 or more)"
[ "${frames:-0}" -ge 3 ] && record "17a frames" pass "$frames frames" || record "17a frames" fail "${frames:-0} frames"
[ "${errors:-1}" = 0 ] && record "17b capture errors" pass "none" || record "17b capture errors" fail "errors=${errors:-?}, see probe.out"
jpgs="$(find "$OUT/frames" -name '*.jpg' 2>/dev/null | head -n 50)"
bad=0
for j in $jpgs; do
  w="$(sips -g pixelWidth "$j" 2>/dev/null | awk '/pixelWidth/{print $2}')"
  [ "${w:-0}" -gt 0 ] || bad=$((bad + 1))
done
[ -n "$jpgs" ] && [ "$bad" = 0 ] && record "17c JPEGs" pass "$(echo "$jpgs" | wc -l | tr -d ' ') files decode" || record "17c JPEGs" fail "missing or undecodable JPEGs"
record "17d window only" manual "open $OUT/frames and check each JPEG shows one window, no desktop"

# --- The app ---------------------------------------------------------------
say "Steps 7-10, 15, 23-27: the app (temporary data dir)"
pkill -f "$BIN" 2>/dev/null; sleep 1
# The app must get the temporary data dir through its environment. `open
# --env` passes it; where that option is missing, launchctl sets it for the
# user session for a few seconds, around the launch only.
if ! open -n -a "$APP" --env "WORKLENS_DATA_DIR=$DATA" --env "WORKLENS_RUN_DIR=$RUN" 2>>"$OUT/commands.log"; then
  launchctl setenv WORKLENS_DATA_DIR "$DATA"
  launchctl setenv WORKLENS_RUN_DIR "$RUN"
  open -n -a "$APP"
  sleep 5
  launchctl unsetenv WORKLENS_DATA_DIR
  launchctl unsetenv WORKLENS_RUN_DIR
fi
pid=""
for _ in $(seq 1 30); do pid="$(pgrep -f "$BIN" | head -n1)"; [ -n "$pid" ] && break; sleep 1; done
[ -n "$pid" ] && record "7a app starts" pass "pid $pid" || { record "7a app starts" fail "no process"; cat "$RESULTS"; exit 1; }
DB="$DATA/worklens.db"
LOGS="$DATA/logs"
# Stop at once if the app did not take the temporary data dir: the checks
# below must never run against your real WorkLens data.
for _ in $(seq 1 20); do [ -f "$DB" ] && break; sleep 1; done
if [ ! -f "$DB" ]; then
  record "7b temporary data dir" fail "the app did not create $DB; it was quit so your real data stays untouched"
  kill "$pid" 2>/dev/null
  cat "$RESULTS"; exit 1
fi
record "7b temporary data dir" pass "$DATA"
q() { sqlite3 -readonly "$DB" "$1" 2>/dev/null; }
logs_have() { grep -rqs -- "$1" "$LOGS"; }
sleep 4
if ! logs_have 'Paired'; then
  open "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
  ask "Turn on WorkLens ($APP) under Accessibility, and under Screen Recording. If WorkLens is already listed from an older build, remove it with the minus button and add it again."
fi
for _ in $(seq 1 10); do logs_have 'Paired' && break; sleep 1; done
logs_have 'Paired' && record "9 accessibility granted" pass "link Paired in the log, no restart" || record "9 accessibility granted" fail "no 'Paired' link in $LOGS"

PROC="$(osa "tell application \"System Events\" to get name of first process whose unix id is $pid")"
[ -n "$PROC" ] && record "25a System Events sees the app" pass "process \"$PROC\"" || record "25a System Events sees the app" fail "see osascript.log"
activate() { osa "tell application \"System Events\" to set frontmost of process \"$PROC\" to true"; sleep 1; }
keys() { activate; osa "tell application \"System Events\" to keystroke \"$1\" using {$2}"; sleep 2; }
state() { q "select state from sessions order by id desc limit 1"; }
# Waits up to 12 s for the newest session to reach state $1 (the tray and
# the session settle on a 2 s poll).
wait_state() { for _ in $(seq 1 12); do [ "$(state)" = "$1" ] && return 0; sleep 1; done; return 1; }
wait_not_state() { for _ in $(seq 1 12); do [ "$(state)" != "$1" ] && return 0; sleep 1; done; return 1; }

keys s "command down, shift down"
wait_state recording && record "10 start (Cmd+Shift+S)" pass "session recording" || record "10 start (Cmd+Shift+S)" fail "session state: $(state)"
for app in TextEdit Calculator Finder; do open -a "$app"; sleep 3; done
activate; sleep 3
open -a TextEdit; sleep 3
apps="$(q "select count(distinct app_id) from events where source='shell' and hidden=0 and app_id is not null")"
[ "${apps:-0}" -ge 3 ] && record "13c app events" pass "$apps distinct bundle ids" || record "13c app events" fail "${apps:-0} distinct apps"
q "select distinct app_id from events where source='shell' and hidden=0" > "$OUT/app_ids.txt"
self="$(q "select count(*) from events where hidden_reason='self'")"
leak="$(q "select count(*) from events where hidden=1 and (title is not null or url is not null)")"
[ "${self:-0}" -ge 1 ] && record "15a own window hidden" pass "$self self rows" || record "15a own window hidden" fail "no hidden self row"
[ "${leak:-1}" = 0 ] && record "15b hidden rows carry nothing" pass "no title or URL" || record "15b hidden rows carry nothing" fail "$leak hidden rows with a title or URL"

if security find-generic-password -s com.nadelacruz.worklens -a frame-key >/dev/null 2>&1; then
  record "23 Keychain frame key" pass "item frame-key exists"
else
  record "23 Keychain frame key" manual "no frame-key item yet (created at the first capture, which needs an API key)"
fi

# Menu bar: the item, its menu, Pause and Resume.
menu="$(osa "tell application \"System Events\" to tell process \"$PROC\" to get name of every menu item of menu 1 of menu bar item 1 of menu bar 2")"
echo "$menu" > "$OUT/menubar.txt"
case "$menu" in *Pause*Open\ WorkLens*Quit*) record "25b menu-bar menu" pass "$menu" ;; *) record "25b menu-bar menu" fail "menu: ${menu:-none}" ;; esac
osa "tell application \"System Events\" to tell process \"$PROC\" to click menu item \"Pause\" of menu 1 of menu bar item 1 of menu bar 2" >/dev/null
wait_state paused && record "25c menu Pause" pass "session paused" || record "25c menu Pause" fail "state: $(state)"
osa "tell application \"System Events\" to tell process \"$PROC\" to click menu item \"Resume\" of menu 1 of menu bar item 1 of menu bar 2" >/dev/null
sleep 3 # the menu shows "Resume" after the next tray push
wait_state recording && record "25d menu Resume" pass "session recording" || record "25d menu Resume" fail "state: $(state)"

# Close while recording hides the window and keeps recording.
keys w "command down"
wins="$(osa "tell application \"System Events\" to count windows of process \"$PROC\"")"
if kill -0 "$pid" 2>/dev/null && [ "$(state)" = recording ]; then
  record "26 Cmd+W while recording" pass "process alive, recording, windows=$wins"
else
  record "26 Cmd+W while recording" fail "alive=$(kill -0 "$pid" 2>/dev/null && echo yes || echo no) state=$(state)"
fi
osa "tell application \"System Events\" to tell process \"$PROC\" to click menu item \"Open WorkLens\" of menu 1 of menu bar item 1 of menu bar 2" >/dev/null; sleep 2
wins="$(osa "tell application \"System Events\" to count windows of process \"$PROC\"")"
[ "${wins:-0}" -ge 1 ] && record "25e menu Open WorkLens" pass "window back" || record "25e menu Open WorkLens" fail "windows=${wins:-?}"

keys 2 "command down"; keys 1 "command down"
record "27a Cmd+1..4" manual "the script pressed Cmd+2 then Cmd+1; check the view changed (no database trace)"
keys s "command down, shift down"
wait_not_state recording && record "27b stop (Cmd+Shift+S)" pass "state $(state)" || record "27b stop (Cmd+Shift+S)" fail "still recording"

osa "tell application \"System Events\" to tell process \"$PROC\" to click menu item \"Quit\" of menu 1 of menu bar item 1 of menu bar 2" >/dev/null
for _ in $(seq 1 15); do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
kill -0 "$pid" 2>/dev/null && { record "25f menu Quit" fail "still running"; kill "$pid"; } || record "25f menu Quit" pass "app exited"

# Privacy: no secrets or titles in the logs.
if grep -rqs -e 'sk-or-' -e 'Untitled' "$LOGS"; then record "log privacy" fail "a key or a window title in $LOGS"; else record "log privacy" pass "no key or title in the logs"; fi

# --- Step 29: browser helper paths (temporary HOME) -------------------------
say "Step 29: browser helper install into a temporary HOME"
FH="$OUT/home"
mkdir -p "$FH/Library/Application Support/Google/Chrome" "$FH/Library/Application Support/Firefox"
HOME="$FH" "$CLI" browser-helper install > "$OUT/helper.txt" 2>&1
if [ -f "$FH/Library/Application Support/Google/Chrome/NativeMessagingHosts/com.nadelacruz.worklens.json" ] \
   && [ -f "$FH/Library/Application Support/Mozilla/NativeMessagingHosts/com.nadelacruz.worklens.json" ]; then
  record "29 helper manifests" pass "Chrome and Firefox manifests written"
else
  record "29 helper manifests" fail "see helper.txt and $FH/Library"
fi

# --- Manual steps ------------------------------------------------------------
for s in "12 Screen Recording relaunch prompt" "16 hide an app (picker)" "18 window switch during capture" \
         "19 two displays" "20 lock and unlock" "21 idle threshold" "22 sleep and wake" \
         "24 locked Keychain" "28 Copy for Email into Mail and TextEdit" "30 Zen manifest path" "31 browser work profile"; do
  record "$s" manual "see docs/probes/macos-manual.md"
done

say "Results"
cat "$RESULTS"
echo
echo "Logs, frames and results: $OUT (delete it when done)"
[ "$FAILS" = 0 ]
