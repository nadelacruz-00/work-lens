# Wave S3 — Platform trait, GNOME Shell extension and the D-Bus client

Spec (binding authority): `/home/nadelacruz/.gstack/projects/work-lens-linux/nadelacruz-unknown-design-20261022-151646.md`.
Read only the line ranges a task cites. Spec tasks covered: T6 (probe, see Task 5), T7, T19, T23, T24, T35 and the
extension half of T31 (panel-button tray, eng review 2 D8). Key spec ranges: Platform trait 171-190; event model and
AFK/lock 193-240 (esp. 232-239); GNOME Shell extension 352-390; Section 1 F1/F5 and state machines 1207-1275;
Section 2 platform rows 1354-1359 and 1381-1387; tray (search "Tray (Pass 5; mechanism decided"); D8 (search "R17").

## Global Constraints

- Repository root `/home/nadelacruz/Development/work-lens-linux`, branch `v2/s3-gnome` (stacked on `v2/s2-core`). Never
  push, never create remotes, never touch other branches.
- Rust checks per task: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (build the frontend first: `npm run build` in apps/desktop; WebKitGTK headers are installed on this machine)
  (prefix `export PATH=$HOME/.cargo/bin:$PATH`). Extension checks: `gjs -m extensions/gnome-shell/tests/run.js` and
  `node --check` on every `.js` file under `extensions/gnome-shell/` (syntax only; `gi://` imports are not resolved).
- Never install, enable, disable or reload GNOME Shell extensions on this machine, never write to the user's keyring,
  never start `gnome-shell`. Live GNOME behaviour is verified manually by the user later (Task 5 writes the procedure).
- Crate boundaries: `worklens-platform` (trait, shared types, `null` module) depends only on `worklens-core` for
  `Secret`/`BoxFuture`; `worklens-platform-linux-gnome` is `#![cfg(target_os = "linux")]` and its OS-only dependencies
  sit under `[target.'cfg(target_os = "linux")'.dependencies]`. `core` never depends on a platform crate.
- D-Bus names (exact): bus name `org.gnome.Shell.Extensions.WorkLens`, object path
  `/org/gnome/Shell/Extensions/WorkLens`, interface `org.gnome.Shell.Extensions.WorkLens`. Interface version constant
  `1` (both sides). Extension UUID `worklens@nadelacruz-00.github.io`. Own app id `com.nadelacruz.worklens`.
  Pair file `~/.local/share/gnome-shell/worklens/pair` (directory 0700, file 0600, 32 random bytes hex-encoded = 64
  ASCII chars, no newline).
- D-Bus interface (exact; Task 2 writes it to `extensions/gnome-shell/dbus.xml`, Tasks 3-4 consume it):
  - `Pair(s token) -> (b ok)`; `GetInfo() -> (s json)` returning `{"version":"<metadata version-name>","interface":1}`;
  - `CaptureFocused(s token, b include_cursor, u scale_percent, u jpeg_quality) -> (ay jpeg)`; errors as D-Bus error
    names `org.gnome.Shell.Extensions.WorkLens.Error.{NoFocus,NoCapture,AccessDenied,BadArgs}`;
  - `PickWindow(s token) -> (s wm_class)` (same error names plus `...Error.Timeout`);
  - `SetStatus(s token, s state, s label)` with `state ∈ {idle, recording, paused, degraded}`;
  - signals `FocusChanged(s json)`, `Locked()`, `Unlocked()`, `Idle()`, `Active()`, `MenuAction(s action)` with
    `action ∈ {pause_resume, stop_summarize, open, quit}`.
  - `FocusChanged` JSON: `{"wmClass": string|null, "title": string|null, "pid": number|null, "windowId": number|null,
    "hidden": bool, "ts": <ms since epoch>}`; when hidden, `wmClass`, `title`, `pid` and `windowId` are null.
- Capture bounds (validated on both sides): `scale_percent` 10..=100, `jpeg_quality` 30..=95. Defaults 60 / 70 (V1).
- TDD for every behaviour (RED then GREEN). GJS shell-integration code that cannot run outside gnome-shell is kept
  thin and delegates every decision to tested `lib/` modules.
- Commits: conventional prefix, imperative subject, body ends with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`; stage files explicitly.

### Task 1: Complete the Platform trait and the null platform

Spec: Platform trait 171-190, Section 2 platform rows 1354-1359, tray paragraph (D8), eng review 2 T35.
In `crates/platform` add: `core::BoxStream` alias is NOT in core; define `pub type BoxStream<'a, T> =
Pin<Box<dyn futures_core::Stream<Item = T> + Send + 'a>>` in `platform` (dependency `futures-core`).
Types: `FocusEvent { wm_class: Option<String>, title: Option<String>, pid: Option<u32>, window_id: Option<u64>,
hidden: bool, ts_ms: i64 }`; `SessionSignal { Locked, Unlocked, Idle, Active }`; `PlatformEvent { Focus(FocusEvent),
Session(SessionSignal), ExtensionGone, ExtensionBack }`; `CaptureRequest { include_cursor: bool, scale_percent: u32,
jpeg_quality: u32 }` with `CaptureRequest::new(...) -> Result<Self, CaptureError>` enforcing the bounds and
`Default` = (false, 60, 70); `CapturedFrame { jpeg: Vec<u8>, captured_at_ms: i64 }`; `CaptureError { NoFocus, Hidden,
AccessDenied, NotPaired, ExtensionGone, ExtensionTooOld { need: u32, found: u32 }, BadArgs(String), Timeout,
Backend(String) }`; `TrayState { Idle, Recording { label: String }, Paused { label: String }, Degraded }`;
`TrayAction { PauseResume, StopSummarize, Open, Quit }`.
Trait `Platform: Send + Sync`: `fn events(&self) -> BoxStream<'static, PlatformEvent>`;
`fn capture_focused<'a>(&'a self, req: CaptureRequest) -> BoxFuture<'a, Result<CapturedFrame, CaptureError>>`;
`fn pick_window<'a>(&'a self) -> BoxFuture<'a, Result<String, CaptureError>>`; `fn keystore(&self) -> &dyn Keystore`;
`fn capabilities(&self) -> Capabilities`; `fn set_tray<'a>(&'a self, state: &'a TrayState) -> BoxFuture<'a, ()>`;
`fn tray_actions(&self) -> BoxStream<'static, TrayAction>`.
`NullPlatform` implements it: empty streams, `capture_focused`/`pick_window` → `Err(ExtensionGone)`, `set_tray` no-op,
keystore = an always-unavailable keystore (move/reuse S2's `UnavailableKeystore` so it is available without the
`test-util` feature), capabilities all false (existing test stays).
Tests: CaptureRequest bounds (9, 10, 100, 101 scale; 29, 30, 95, 96 quality); NullPlatform streams end immediately;
capture/pick return ExtensionGone; keystore get returns Unavailable.

### Task 2: Extension logic modules, the D-Bus XML and the gjs test harness

Spec: 352-390, T24 (search "R3" in the eng review ledger: `lib/{pairing,capture,signals}.js`, `gjs -m` tests under a
fake `global`, CI step `apt install gjs`). Create under `extensions/gnome-shell/`:
- `dbus.xml`: the interface from Global Constraints, exactly.
- `lib/pairing.js`: `PairingState` class: `pair(token, senderUniqueName, readPairFile)` compares with a constant-time
  string compare against the file's current content (read on every call; missing file → `NotPaired`; empty token →
  `false`), binds the sender on success (a newer valid pair replaces the old binding), `isAllowed(sender)`,
  `release(sender)` when that name vanishes.
- `lib/policy.js`: `captureDecision({focusWindow, wmClass, hiddenApps, locked})` → `ok | NoFocus | NoCapture`
  (`com.nadelacruz.worklens` is always hidden, cannot be removed; locked screen → NoCapture); `validateCaptureArgs(scale,
  quality)` → error string or null (bounds from Global Constraints); `TRAY_STATES`, `MENU_ACTIONS` constants.
- `lib/signals.js`: `focusPayload({wmClass, title, pid, windowId, hiddenApps, now})` → JSON string per Global
  Constraints (hidden → nulls); `idleTransition(prevIdle, idleMs, thresholdMs)` → `'Idle' | 'Active' | null`.
- `tests/run.js` (entry: `gjs -m tests/run.js`) with a tiny assert/describe harness (no npm deps) and test files
  `tests/{pairing,policy,signals}.test.js` covering: token match/mismatch/empty/missing file; rebinding to a newer
  caller; release on vanish; own app always NoCapture; hidden app NoCapture; locked NoCapture; bounds 9/10/100/101,
  29/30/95/96; hidden payload nulls and keeps `ts`; idle boundary (threshold 300000 ms: 299999 → null, 300000 → Idle;
  then activity → Active).
- CI: add a job `gnome-extension` to `.github/workflows/ci.yml` on `ubuntu-24.04`: `sudo apt-get install -y gjs`,
  then `gjs -m extensions/gnome-shell/tests/run.js`, then `node --check` every `.js` under `extensions/gnome-shell`.
  The harness exits non-zero on any failure.

### Task 3: Extension shell integration (signals, capture, picker, panel button, packaging)

Spec: 352-390, T19 (composite_to_stream path, see 356-362), D8 tray paragraph, AFK/lock 232-239, session modes
`["user", "unlock-dialog"]`, GSettings hidden apps (364-366). Uses Task 2's modules for every decision. Files:
`extension.js`, `metadata.json` (uuid from Global Constraints, `name` "WorkLens", `shell-version` ["46","47","48","49","50"],
`session-modes` ["user","unlock-dialog"], `version-name` "0.1.0", `settings-schema`
`org.gnome.shell.extensions.worklens`), `schemas/org.gnome.shell.extensions.worklens.gschema.xml` (key `hidden-apps`
`as` default `[]`; key `idle-threshold-minutes` `u` default 5, range 1-30), `lib/dbus-service.js` (exports the
interface from `dbus.xml` with `Gio.DBusExportedObject`, owns the bus name, reads the sender's unique name from the
invocation), `lib/capture-shell.js` (T19 mechanics exactly as spec 356-362), `lib/picker.js` (PickWindow: the next
window that receives focus within 30 s after the call is returned by `wm_class`, shown with a `Main.notify` "Click the
window to hide"; timeout → `Error.Timeout`), `lib/panel.js` (PanelMenu.Button with symbolic icons per state, an
insensitive label item, then "Pause"/"Resume", "Stop & Summarize", "Open WorkLens", "Quit" emitting `MenuAction`;
icons as small symbolic SVGs in `icons/`), `pack.sh` (runs `glib-compile-schemas` and `gnome-extensions pack` into
`dist/`; `dist/` gitignored). Focus tracking via `global.display` `notify::focus-window`; idle via
`global.backend.get_core_idle_monitor()` watches; lock via `Main.sessionMode` / `Main.screenShield` signals. Every
handler is disconnected in `disable()`. Verification: `node --check` on all files, the Task 2 harness still passes, and
`glib-compile-schemas --strict --dry-run schemas/` succeeds. No live run.

### Task 4: GNOME D-Bus client in platform-linux-gnome with contract tests

Spec: F5 pairing (1241-1247), Section 2 rows, T23 (token only in the pair file), version check (1307), NameOwnerChanged
re-pair, T35. Dependencies: `zbus` (tokio feature), `getrandom`, `serde_json`, `tokio`. `GnomePlatform` implements
Task 1's `Platform`: on `connect()` it ensures the pair file (create dir 0700/file 0600 with a fresh token if missing or
empty; never log the token), calls `GetInfo` (interface < 1 → `ExtensionTooOld`), `Pair`; watches `NameOwnerChanged`
for the bus name → emits `ExtensionGone`/`ExtensionBack` and re-pairs on appearance; maps D-Bus error names to
`CaptureError` (AccessDenied → one re-pair then retry once, still denied → `AccessDenied`); parses `FocusChanged` JSON
into `FocusEvent` (malformed JSON → `tracing::warn!` with the payload length only, event dropped); `set_tray` calls
`SetStatus`; `MenuAction` becomes `TrayAction`. The keystore is S2's `SecretServiceKeystore`.
Contract tests (`crates/platform-linux-gnome/tests/contract.rs`): start a private bus with `dbus-daemon --session
--nofork --print-address` (skip with a clear message if the binary is missing), serve a fake extension implementing
the interface in Rust (zbus `#[interface]`) in the same test, and cover: pair → capture returns the fake's JPEG bytes;
a second connection calling `CaptureFocused` gets AccessDenied; fake restarted (name released and re-acquired) →
`ExtensionGone` then `ExtensionBack` then automatic re-pair; pair file missing → created with mode 0600 and pairing
succeeds; interface 0 → `ExtensionTooOld`; malformed FocusChanged dropped and the next valid one delivered;
`MenuAction("quit")` → `TrayAction::Quit`. Add `dbus` to the Linux apt list in CI if `dbus-daemon` is not on the runner
image (check `ubuntu-24.04` docs; adding the package is harmless).

### Task 5: `worklens probe gnome` and the manual verification procedure

Spec: The Assignment (T6), Section 6 assertion 6 (zero consent dialogs is manual), T26, `docs/probes/gnome-capture.md`.
CLI `worklens probe gnome --minutes <n> [--out <dir>]` (cli gains a `platform-linux-gnome` dependency on Linux only):
connects with `GnomePlatform`, captures 1.5 s after each focus change and every 60 s, writes JPEGs to
`$XDG_RUNTIME_DIR/worklens-probe/` (or `--out`), and at the end prints one line `frames=<n> capture_ms_p50=<n>
capture_ms_p95=<n> errors=<n> gone=<n>` plus per-error counts. Integration test: run the probe against the Task 4 fake
bus for 2 s with an injected fast clock/interval and assert the summary line format and frame count. Update
`docs/probes/gnome-capture.md` with the manual procedure for the user: install with `pack.sh` + `gnome-extensions
install`, log out/in (Wayland), run the probe for 30 minutes including one lock/unlock and one suspend/resume, record
`dialogs=<count seen> frames=<n> leaks=<gnome-shell RSS delta>` on line 1, the kernel and GNOME versions, and
`capture_ms` from the summary. Never run the probe against the real session bus in tests.
