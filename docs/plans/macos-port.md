# Plan: port WorkLens V2 to macOS

Status: draft, 2026-12-04. Base: `v2/s8-release` at `2774e72`.
Target: macOS only. Linux support is removed. No backward compatibility.

## 1. Facts from the survey

- The `Platform` trait in `crates/platform` is already OS-neutral. The core crate has no OS calls.
- All GNOME code is in `crates/platform-linux-gnome` (about 5,400 lines with tests) and `extensions/gnome-shell` (about 880 lines of JS).
- Linux leaks outside that crate in a small set of places:
  - `apps/desktop/src-tauri/src/startup.rs`: XDG data dir, `XDG_RUNTIME_DIR` socket, `GnomePlatform` construction.
  - `crates/cli/src/browser_host/*`: XDG socket path, `/proc/<ppid>/comm`, Linux native-messaging manifest paths.
  - `crates/cli/src/doctor.rs` and `probe*`: extension, pair-file and D-Bus checks.
  - `crates/core/src/telemetry/logging.rs`: `~/.local/share` log path.
  - Copy, notices and docs: about 300 lines that name GNOME, Wayland or the extension.
- The workspace forbids `unsafe_code`. macOS framework calls through `objc2` need `unsafe`.
- This host is Linux aarch64. It has the `aarch64-apple-darwin` Rust target, but no clang and no macOS SDK.
  Crates with C code (`ring`, `rusqlite`) do not compile for macOS here.
  Thus, a Mac or a macOS CI runner must do all macOS builds and tests.

## 2. Architecture decisions

### 2.1 In-process native layer, no helper

The GNOME extension existed only because GNOME Wayland hides focus and capture from apps.
macOS gives these to any app that has the user's permission.
A new crate `crates/platform-macos` implements `Platform` in-process with `objc2` bindings.
Consequences:

- The pairing token, the pair file, `GetInfo` versions and the token-theft guard are removed.
- `LinkStatus`, `ExtensionGone` and `ExtensionBack` are replaced with permission states (see 2.3).
- The TCC permissions attach to `WorkLens.app`. The sidecar CLI never captures.

The crate sets `#![allow(unsafe_code)]` at crate level. All other crates keep `forbid`.
Each `unsafe` block gets a `// SAFETY:` comment.

### 2.2 Mapping of each GNOME function

| Function | GNOME (now) | macOS (new) |
| --- | --- | --- |
| Focused app | Extension `FocusChanged` | `NSWorkspace` `didActivateApplicationNotification` |
| Focused window and title | Extension `FocusChanged` | `AXObserver` on the front app: `kAXFocusedWindowChangedNotification`, `kAXTitleChangedNotification`, `kAXMainWindowChangedNotification` |
| App identity (`wm_class`) | `WM_CLASS` | Bundle identifier, for example `com.google.Chrome`. Fallback: executable name. No identity: hidden as `NoClass`. |
| Window id | Mutter window id | `CGWindowID`, matched by PID, bounds and title from `SCShareableContent`. No match: `window_id = None`, capture fails closed. |
| Capture | `Shell.Screenshot` of focused window | ScreenCaptureKit `SCScreenshotManager.captureImage` with `SCContentFilter(desktopIndependentWindow:)`. Scale and JPEG quality as now. |
| Lock and unlock | Extension signals | `NSDistributedNotificationCenter`: `com.apple.screenIsLocked`, `com.apple.screenIsUnlocked` |
| Sleep and wake | logind `PrepareForSleep` | `NSWorkspace` `willSleepNotification`, `didWakeNotification` |
| Idle and active | Extension idle monitor | Poll `CGEventSourceSecondsSinceLastEventType` each 5 s against the threshold |
| Keystore | Secret Service (`oo7`) | Keychain generic password (`security-framework` crate) |
| Tray | Extension `PanelMenu.Button` | Tauri `TrayIconBuilder` (`NSStatusItem`) in the desktop crate |
| Window picker | Extension click picker | "Pick an app" list in the UI from `NSWorkspace.runningApplications`. The extension click picker has no macOS equivalent. |
| Hidden apps and idle threshold | Extension GSettings | WorkLens settings in SQLite (core `settings`) |
| Single instance and browser socket | `$XDG_RUNTIME_DIR/worklens/events.sock` | `~/Library/Application Support/WorkLens/run/events.sock` (directory 0700) |
| Data, frames | `~/.local/share/worklens` | `~/Library/Application Support/WorkLens` |
| Logs | `~/.local/share/worklens/logs` | `~/Library/Logs/WorkLens`, same JSON format and 7-day retention |

### 2.3 Permissions replace pairing

macOS needs two TCC permissions:

- **Accessibility** (`AXIsProcessTrustedWithOptions`) for window titles and window focus.
- **Screen Recording** (`CGPreflightScreenCaptureAccess`, `CGRequestScreenCaptureAccess`) for capture.

New `Capabilities` rules:

- Without Accessibility: `focus = false`. Events carry the app only. The session shows "Degraded".
- Without Screen Recording: `capture = false`. Capture skips every frame (fail closed).
- `PlatformEvent::Link(LinkStatus)` becomes `PlatformEvent::Permissions { accessibility, screen_recording }`.
- The first-run checklist gets two rows with "Open System Settings" buttons (`x-apple.systempreferences:` URLs).

macOS 15 and later show a periodic Screen Recording reminder to the user. The app must survive a revoke at any time: a capture with `SCStreamErrorUserDeclined` sets `capture = false` and raises a notice.

### 2.4 Privacy invariants on macOS

- Own app: the focus of bundle id `com.nadelacruz.worklens` is hidden as `OwnApp`.
- Hidden apps are checked by bundle id before any title read. A hidden event stores no title.
- Secure input and the login window: an AX title read that fails gives a hidden `NoClass` event, never a guess.
- Capture captures one window only (`desktopIndependentWindow`), never the display.
- Before a capture, the platform checks again that the window is still frontmost. Otherwise it returns `NoFocus`.
- Browsers share one bundle id across profiles. The browser gate in `crates/core/src/events/gate.rs` stays unchanged.
  The blur-latency trap still applies: the AX focus event arrives fast, the native-host blur arrives slow.
- Keychain locked or access denied (`errSecInteractionNotAllowed`, `errSecAuthFailed`): capture pauses. No plain-file fallback.

### 2.5 Code signing is a hard requirement

TCC grants and Keychain ACLs bind to the code signature. An unsigned or ad hoc signed build gets new prompts after each rebuild.
Thus:

- Development builds use a stable self-signed "WorkLens Dev" certificate, or an Apple Development certificate.
- Release builds use a Developer ID Application certificate, the hardened runtime and notarization.
- The sidecar `worklens` binary is signed with the same identity.

## 3. Work waves

Each wave ends with green checks on a macOS runner (`macos-14`, Apple silicon).

### M1. Workspace on macOS (no native code)

1. Delete `crates/platform-linux-gnome`, `extensions/gnome-shell`, `cli probe` (GNOME part) and `crates/cli/tests/probe_gnome.rs`.
2. Remove the `target_os = "linux"` blocks. Keep the logic, make it macOS or `unix`.
3. Add `crates/core` path helpers: `data_dir`, `log_dir`, `run_dir` for macOS. Update `startup.rs` and `logging.rs`. Replace the XDG tests.
4. Browser host: new manifest paths and browser config dirs for macOS (Chrome, Chromium, Brave, Firefox, Zen). Read the parent name with `libproc` `proc_pidpath`.
5. Tauri config: `bundle.targets = ["app", "dmg"]` and `macOS.minimumSystemVersion = "14.0"`. Window: `titleBarStyle = "Overlay"`, `hiddenTitle = true`, keep `decorations = true` so the traffic lights show.
6. CI: replace the Ubuntu jobs with `macos-14`. Remove the WebKitGTK install step.
7. The app starts with the `null` platform on macOS. All existing tests pass.

### M2. `crates/platform-macos`: focus, session signals, keystore

1. Create the crate with `objc2`, `objc2-foundation`, `objc2-app-kit`, `objc2-application-services`, `objc2-core-graphics`, `security-framework`.
2. Run the AppKit observers on the main thread (Tauri owns the run loop). Send events to tokio through an `mpsc` channel.
3. Implement focus: app activation, then AX observer for window and title changes. Debounce title changes as the extension did.
4. Implement lock, unlock, sleep, wake and idle.
5. Implement `KeychainKeystore` for `SecretItem` (service `com.nadelacruz.worklens`).
6. Keep a pure `policy` module (hidden reason, own app, title rules) with unit tests that run on any OS. Port the cases from `extensions/gnome-shell/tests`.

### M3. Capture

1. Implement `capture_focused` and `CaptureRequest::window_id` with ScreenCaptureKit.
2. Scale and encode to JPEG in Rust (`image` crate is already a dependency). Keep 60 % scale and quality 70.
3. Map ScreenCaptureKit errors to `CaptureError` (`AccessDenied`, `NoFocus`, `Timeout`, `Backend`).
4. Add a manual probe: `worklens probe macos` prints focus events and writes JPEGs to a temp dir. It runs inside the signed app bundle only.

### M4. Permissions, tray, picker, settings

1. Replace `LinkStatus` with permission states in `crates/platform`, the session and the notices.
2. Move hidden apps and idle threshold into core settings. Remove `extension_settings` from the trait.
3. Tray: Tauri tray icon with the same states and actions (`TrayState`, `TrayAction`). Template icons for the menu bar.
4. Picker: running-apps list in the Privacy screen.
5. Copy: replace the `extension.*` notice group with `permissions.*`. Add `###` headings in `docs/TROUBLESHOOTING.md`. Keep `troubleshooting.test.ts` green.
6. Doctor: replace extension, pair-file and ipc checks with accessibility, screen-recording, keychain, browser-host, socket and database checks.

### M5. Packaging and release

1. `scripts/prepare-sidecar.sh` for `aarch64-apple-darwin` (and `x86_64-apple-darwin` if Intel is in scope).
2. Signing, hardened runtime, entitlements, notarization with `notarytool`, staple. `release.yml` on `macos-14`.
3. Browser extension: no code change expected. Update `pack.sh` docs only.

### M6. Manual checks and docs

1. New probes: `docs/probes/macos-capture.md`, `macos-desktop-manual.md`, `browser-latency.md` (rerun).
2. Rewrite README, AGENTS.md traps, TROUBLESHOOTING, `design-states.md`, handover.

## 4. Risks

- **Window id match.** AX gives no public `CGWindowID`. Matching by PID, title and bounds can fail for two windows with the same title. Rule: an ambiguous match means no capture.
- **Screen Recording re-prompts** on macOS 15 and later can stop capture without warning. The notice and a doctor line cover this.
- **Main-thread rules.** AX and AppKit calls must run on the main thread. A deadlock with Tauri's event loop is possible. M2 must test this early.
- **No local macOS build.** Every native change needs a Mac or a CI run. Feedback is slow.
- **Clipboard HTML.** `arboard` HTML on macOS needs a test in Mail and in a plain-text editor.

## 5. Open questions for the owner

1. Minimum macOS version: 14 (needed for `SCScreenshotManager`) or later?
2. Apple silicon only, or a universal binary with Intel?
3. Is a paid Apple Developer account available for Developer ID signing and notarization?
4. Is a Mac available for manual checks, or only GitHub `macos-14` runners?
5. Branch: a new branch `macos/m1-workspace` from `v2/s8-release`, or a different base (for example `main` after the 9 PRs merge)?

## 6. Status (2026-12-04)

Branch `macos/m1-workspace`. All checks pass on Linux (`cargo fmt`, `cargo clippy -D warnings`, 1144 Rust tests, 552 frontend tests). The whole workspace also passes `cargo clippy --target aarch64-apple-darwin -D warnings` with a stub C compiler. Nothing has been linked or run on a Mac.

| Wave | State |
| --- | --- |
| M1 workspace | Done. GNOME crate and extension removed, macOS paths, browser manifests, Cmd shortcuts, traffic lights, CI and release on `macos-15`. |
| M2 focus, session, Keychain | Done (untested on a Mac). Sampler thread instead of AX observers: simpler, and no main-thread dependency on Tauri. |
| M3 capture | Done (untested on a Mac). The `probe capture` CLI command replaces `probe gnome`. |
| M4 tray, copy, doctor | Done except one rename. Menu-bar item with template icons, permission copy, TROUBLESHOOTING, doctor lines, Screen Recording state in the degraded notice, app picker. Open: rename `LinkStatus` and the `extension.*` copy keys to permission terms (code clarity only). |
| M5 signing | Workflow ready: `release.yml` signs, notarizes and checks the bundle when the `APPLE_*` secrets exist. Open: the secrets themselves (a Developer ID certificate and an app-specific password). |
| M6 docs and probes | Done for the repo: README, AGENTS.md, TROUBLESHOOTING, `docs/probes/macos-manual.md`, Linux probes marked as records (`design-states.md` has no GNOME text). Open: the handover (`docs/HANDOVER.md` is untracked and was not changed). |

Known flaky test: `crates/cli/tests/doctor.rs` `offline_with_nothing_installed_exits_zero_with_warnings` failed once (line count) in one full workspace run on Linux. It did not fail again in 3 full runs and 30 parallel runs. Cause not found.

Next step: run `docs/probes/macos-manual.md` on a Mac.
