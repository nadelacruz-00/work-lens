# Wave S6a — Desktop shell: session wiring, notices, chrome, tray and theme

> **For agentic workers:** REQUIRED SUB-SKILL: use superpowers:subagent-driven-development (or
> superpowers:executing-plans) to implement this plan task by task. Each task's steps are checkboxes.

Spec (binding authority): `/home/nadelacruz/.gstack/projects/work-lens-linux/nadelacruz-unknown-design-20261022-151646.md`.
Spec tasks covered: T11a, T28, T31 (app part; the extension panel button and `SetStatus`/`MenuAction` landed in
S3), T32, T33 (Costs anchor number is S6b), the app half of T34 (status-bar lines). Key ranges: UI (424-439),
information architecture (441-465), notice primitives (467-496), state matrix (498-541; Live Workspace loading,
error, crash rows and the window-close row), design system reference (566-637: tokens, component inventory,
window chrome 595, tray 607, motion 618, layout and keyboard 626), keystore/AFK/capture policy (212-270),
Section 2 rows (1349-1414), Section 4 interaction table (1536-1554), Section 11 user flow (1788-1802), eng review 2
D3/R3 (search "### R3:"), D4/R4 + OV11 (search "### R4"), D5/R5, D6/R6, D8/R17, D10/R21, R10/R13/R14/R16/R19/R20
(search "### R1"), CEO D12 (search "## currentDecision (WINDOW-CLOSE)").

**Goal:** a desktop process that owns the recording session end to end (platform → core → webview), with the
three notice primitives, the window chrome and close router, the GNOME tray, the Warm Citrus tokens and the
responsive shell that S6b's views plug into.

**Architecture:** all behaviour lives in plain Rust functions over one `AppCore` (session, platform, notices,
settings, LLM handle, helper state) that tests build from fakes; `#[tauri::command]` wrappers and the Tauri
`setup` are one-line shims that are only compile-checked. Rust pushes typed events (`session`, `notice`,
`pairing`, `summary`, `toast`, `close-requested`, `window-hidden`); the React side subscribes first, then
snapshots (R16), through one bridge module that tests mock.

**Tech stack:** Tauri 2.12.5, tokio, `worklens-core` (feature `tokio`), `worklens-platform`,
`worklens-platform-linux-gnome` (Linux only), React 19 + TypeScript 7 + Tailwind 4, vitest 5 + jsdom +
@testing-library/react.

## Global Constraints

- Repository root `/home/nadelacruz/Development/work-lens-linux`, branch `v2/s6a-shell`, stacked on
  `v2/s5-browser` (head `6926c29`). Never push, never create remotes, never touch other branches. Do not commit
  this plan file (the controller does).
- Toolchain: prefix every shell with `export PATH=$HOME/.cargo/bin:$PATH`. npm is always
  `COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2` (written `npm` below), run in `apps/desktop`.
- Checks per task, in this order: `cargo fmt --all -- --check`; `npm run build` in apps/desktop (the Tauri crate
  embeds `dist/`, so the frontend is built before clippy/test); `cargo clippy --workspace --all-targets -- -D
  warnings`; `cargo test --workspace`; `npm test` and `npm run build` in apps/desktop; when the GNOME extension
  is touched, `gjs -m extensions/gnome-shell/tests/run.js`. Tauri-specific: `tauri-build` validates every
  capability permission name at build time (a typo fails `cargo build`); Tauri runtime integration (windows,
  plugins, event emission) is compile-checked only.
- Frontend versions as pinned in `apps/desktop/package.json` (keep them): `@tauri-apps/api ^2.12.4`,
  `react ^19.3.1`, `react-dom ^19.3.1`; dev: `@tailwindcss/vite ^4.3.3`, `@tauri-apps/cli ^2.12.4`,
  `@testing-library/jest-dom ^7.0.1`, `@testing-library/react ^16.3.3`, `@types/react ^19.3.0`,
  `@types/react-dom ^19.3.0`, `@vitejs/plugin-react ^6.1.2`, `jsdom ^29.1.1`, `tailwindcss ^4.3.3`,
  `typescript ^7.0.2`, `vite ^8.3.5`, `vitest ^5.0.5`. New dependencies allowed in this wave, nothing else:
  npm `@fontsource/playfair-display ^5.3.0`, `@fontsource/plus-jakarta-sans ^5.3.0`, `@fontsource/jetbrains-mono ^5.3.0`; cargo (desktop crate)
  `tauri-plugin-dialog = "2.8.3"`, `tauri-plugin-opener = "2.7.2"` (both used from Rust only, so no JS
  permission), `worklens-core` gains feature `tokio`, `tokio` (workspace, features `rt`,
  `rt-multi-thread`, `sync`, `time`, `macros`, `process`, and `signal` for the SIGTERM/SIGINT quit ruled in
  Task 9), `futures-util = "0.3"`, `chrono = "0.4.45"`
  (features `clock`), `tracing` (workspace), `rustix = { version = "1.1", features = ["fs"] }` under
  `cfg(unix)`; dev `tempfile`, `worklens-core` with `["tokio", "test-util"]`, `worklens-platform` with
  `["test-util"]`. If a plugin needs a newer `tauri` 2.x, bump within 2.x and say so in the report. Commit
  `package-lock.json` and `Cargo.lock` changes.
- Layering: `crates/core` never imports `worklens-platform` or Tauri and makes no OS calls beyond the store
  (the free-space probe lives in the desktop crate). Desktop logic sits in plain functions taking `&AppCore`
  (or `&Arc<AppCore>`); a `#[tauri::command]` wrapper only extracts `State<'_, Arc<AppCore>>` and calls it. Every
  command returns `Result<T, CommandError>`; no `unwrap`/`expect`/`panic!` outside `#[cfg(test)]` in
  `apps/desktop/src-tauri` (a panic in an event handler could end a recording).
- Privacy invariants (tests assert them): no DTO or event carries a window title of a hidden row, an event URL,
  a pairing token or token hash, or the API key (the webview only ever learns `hasKey: bool`); the webview never
  renders model or event text as HTML (no `dangerouslySetInnerHTML` anywhere under `apps/desktop/src`); logs
  never contain titles, URLs, tokens or the key (log ids, counts and error codes only).
- Copy: plain, warm, no exclamation marks, no emoji, no illustrations. Every user-visible string lives in
  `apps/desktop/src/copy.ts` (S7's TROUBLESHOOTING test reads it). Strings quoted in a task are exact. Never copy
  Stitch mock text, client, company or person names; use "Client A" / "Project B" in fixtures.
- Design tokens (exact; `theme.css` is the only file with hex values): canvas `#fffaf1`, surface `#ffffff`,
  hairline `#f0e6d8`, text `#231f20`, muted `#766e65`, placeholder `#a39b91` (placeholder only), accent
  `#eb6200`, sage `#2a9d8f`, marigold `#f4a261` (never text), coral `#d9534f`, accent-ink `#c24f00`, sage-ink
  `#1f7a6f`, coral-ink `#b3362f`, marigold-surface `#fdf0e3`, coral-surface `#fbe3e2` (the two status-bar
  tints; decision below). Primary pill: text `#231f20` on accent. Radius: surface 16 px, input 12 px, button
  pill (9999 px), badge/checkbox circle. Type: Playfair Display (headings, anchor numbers), Plus Jakarta Sans
  (body, controls), JetBrains Mono (times, costs, evidence line, tables; data lines 13 px in `#231f20`).
  Shadow: none on surfaces; `0 1px 2px rgba(35,31,32,.06)` on toasts and the modal only. 4-pt grid; card
  padding 20; section gap 24; icon rail 56; sidebar 240; header 56. Focus ring: 2 px `#eb6200`, offset 2,
  keyboard-only (`:focus-visible`), on every interactive element.
- Motion: recording dot breathes 1.6 s, opacity 0.55→1, ease-in-out, stops on Pause; draft reveal 240 ms rise
  of 8 px with opacity, `cubic-bezier(0.16, 1, 0.3, 1)`, sections staggered 40 ms; everything else 120 ms
  opacity or colour only; toasts slide 8 px. `prefers-reduced-motion`: static dot, reveal is a fade, toasts
  appear in place. The pulse is removed while `document.hidden` or the window is hidden to the tray.
- Layout: floor 1024×700; below 1200 px the sidebar becomes the 56 px icon rail; below 1100 px Studio and feed
  stack (Studio max 72 ch). Shortcuts: Ctrl+Shift+S Start/Stop & Summarize, Ctrl+Shift+C Copy for Email,
  Ctrl+, Settings, Ctrl+1..4 views, Ctrl+W close (routes like the glyph), Esc closes the sheet or modal.
- Testing reality: no GUI, GNOME session or browser is available to agents. UI tests are vitest + jsdom against
  components with the bridge mocked; Rust handlers are tested as plain functions against core with fakes
  (in-memory store, `FakeClock`/`FakeTimer`, `FakeLlmClient`, `MemoryKeystore`, the desktop `FakePlatform`);
  platform contract tests use S3's private `dbus-daemon`. Anything needing a real screen goes into
  `docs/probes/desktop-manual.md` (Task 9) as a checklist for the user. Tests never touch the user's session
  bus, keystore, `~/.local/share/worklens` or `$XDG_RUNTIME_DIR/worklens` (temp dirs only).
- TDD for every behaviour (write the test, see it fail, implement, see it pass). Commits: conventional prefix,
  stage files explicitly (never `git add -A`), body ends with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` then
  `Claude-Session: https://claude.ai/code/session_01Nu4ELuWkYqVjFCgwRT2u9g`.

## Review Focus

Inputs the spec implies that are most likely to hurt a real user; each has a test in the named task.

1. A second WorkLens launched while one is recording (desktop launcher clicked twice): it must not open the DB
   or bind anything, show "WorkLens is already running." and exit 0 — Task 4 `second_instance_exits_before_opening_the_store`.
2. The extension disabled and re-enabled mid-recording (or gnome-shell reloaded): Degraded banner while gone,
   cleared on re-pair, the open row closed while gone and the current focus replayed on return — Task 4
   `extension_gone_then_back_closes_then_replays_focus`.
3. Suspend across a timed pause's end, then wake without a lock screen: the session resumes and work time
   restarts at once instead of waiting for the next alt-tab — Task 4 `wake_replays_the_last_focus`.
4. Close pressed in the same instant as Start (status cache not yet refreshed): must hide, never quit a session
   that just started — Task 9 `close_right_after_start_hides`.
5. A notice cleared between the frontend's `listen` and its snapshot reply (keystore unlocked during launch):
   the bar must not resurrect it — Task 7 `a_clear_that_beats_the_snapshot_wins`.

---

### Task 1: Platform hardening the desktop needs (liveness events, relink buffer, sleep/wake, relink)

Spec: carry-forward "From S3 final review (for S6)" (never drop session/liveness events) and "S3 final re-review
(for S6, with M7)" (unbounded relink buffer; no test for held signals from a stale owner); AFK/lock/suspend
(237-245: logind `PrepareForSleep` via zbus closes and reopens); Section 2 NotPaired/AccessDenied rows (the
status bar's [Re-pair] action).

**Files:** modify `crates/platform/src/{types.rs,lib.rs,null.rs}`, `crates/platform-linux-gnome/src/{client.rs,
lib.rs,testing.rs}`, `crates/platform-linux-gnome/tests/contract.rs`; create
`crates/platform-linux-gnome/src/sleep.rs`.

**Interfaces — produces:**
- `worklens_platform::SessionSignal` gains `Sleep` and `Wake`.
- `Platform::relink(&self) -> BoxFuture<'_, ()>` with a default body `Box::pin(async {})`; `GnomePlatform`
  overrides it to run the pairing sequence now (`Shared::relink`, bypassing the on-demand rate limit).
- `BusTarget::System` (new variant); `GnomeConfig.system_bus: Option<BusTarget>`, `None` from `new`,
  `Some(BusTarget::System)` from `session_default()`.
- `testing::FakeLogin1::start(address: &str) -> zbus::Result<FakeLogin1>` with
  `emit_prepare_for_sleep(&self, sleeping: bool) -> zbus::Result<()>` (object `/org/freedesktop/login1`,
  interface `org.freedesktop.login1.Manager`, name `org.freedesktop.login1`).

**Behaviour:**
- Event queue: replace `try_send`-and-drop with a queue that never drops `Session`, `ExtensionGone`,
  `ExtensionBack` or `Link`. Capacity 256: when full, the oldest queued `Focus` is dropped (one warn per
  overflow streak, no payload); with no `Focus` queued, a liveness event is enqueued anyway. Choice:
  `Mutex<VecDeque<PlatformEvent>>` + `tokio::sync::Notify` behind the existing `events()` stream.
- Relink buffer (`pump_signals`' `pending`): capped at 512 messages; on overflow drop the oldest `FocusChanged`
  message, else the oldest message; one warn per relink.
- Sleep: `sleep.rs` subscribes on `config.system_bus` to `PrepareForSleep(b)` and emits
  `Session(Sleep)` for `true`, `Session(Wake)` for `false`, independent of the extension. An unreachable system
  bus logs one warn and emits nothing (lock/idle still work). `NullPlatform` never emits them.

**Tests** (contract, private bus; skip like the existing ones when `dbus-daemon` is missing):
- `liveness_events_survive_a_full_focus_queue`: 300 `FocusChanged` emitted with no consumer, then `Locked` and a
  name release → the consumer receives `Session(Locked)` and `ExtensionGone`, and at most 256 `Focus` events.
- `relink_buffer_is_bounded`: 600 `FocusChanged` while a `Pair` is delayed (`set_pair_delay`) → at most 512
  `Focus` delivered, the last emitted one among them.
- `signals_held_from_a_stale_owner_are_discarded`: extension A emits during a delayed relink, then B takes the
  name and pairs → none of A's held focus events is delivered.
- `prepare_for_sleep_maps_to_sleep_and_wake`: `FakeLogin1` on the private bus as `system_bus` → `true` gives
  `Session(Sleep)`, `false` gives `Session(Wake)`.
- `relink_repairs_after_not_paired`: pair file wrong → `Link(NotPaired)`; fix the file, call `relink()` →
  `Link(Paired)` without a name change.
- `null_platform_relink_is_a_noop` (unit in `null.rs`).

- [ ] Write the six tests; run `cargo test -p worklens-platform-linux-gnome --test contract` and
      `cargo test -p worklens-platform`; see them fail.
- [ ] Implement; run the Global Constraints checks.
- [ ] Commit `fix(platform): never drop liveness events; bound the relink buffer; report sleep and wake`.

### Task 2: Core support for the shell (settings, disk full, cost totals)

Spec: SECRETS D8 (settings hold no secrets), state matrix header cost pill and R-COSTS D3 (`$ / tokens` pill),
Section 2 `StoreError::Io (disk full)` → "Disk full; capture paused", D3/R3 disk source (ENOSPC/SQLITE_FULL on
spill or store write), D10 pause state (one `CapturePaused(reason)`), V1 model default.

**Files:** create `crates/core/src/settings.rs`, `crates/core/src/reports/mod.rs`,
`crates/core/src/reports/cost.rs`; modify `crates/core/src/lib.rs`, `store.rs`, `capture/policy.rs`,
`capture/frames.rs`, `capture/frames/recovery.rs`, `session/mod.rs`, `session/wiring.rs`.

**Interfaces — produces:**
```rust
// core::settings — one JSON row in `settings` under key "app"; serde(default) so later fields need no migration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(default, rename_all = "camelCase")]
pub struct AppSettings {
    pub model: String,               // "google/gemini-2.5-flash"
    pub fallback_models: Vec<String>, // []
    pub never_include: Vec<String>,   // []
    pub capture_scale_percent: u32,   // 60, 10..=100
    pub capture_jpeg_quality: u32,    // 70, 30..=95
    pub capture_period_s: u32,        // 60, 30..=300
    pub spend_cap_usd: f64,           // 15.0, > 0 and <= 10_000
    pub weekly_capacity_hours: u32,   // 40, 1..=168
    pub close_toast_shown: bool,      // false
    pub key_verified: bool,           // false
}
pub enum SettingsError { Invalid(&'static str), Store(StoreError) }   // thiserror
impl AppSettings { pub fn validate(&self) -> Result<(), SettingsError> }
pub fn load(store: &Store) -> Result<AppSettings, StoreError>;        // absent → default; unparsable → default + warn (no content)
pub fn save(store: &Store, s: &AppSettings) -> Result<(), SettingsError>; // validates first
pub fn get_text(store: &Store, key: &str) -> Result<Option<String>, StoreError>;
pub fn set_text(store: &Store, key: &str, value: &str) -> Result<(), StoreError>;
pub fn delete(store: &Store, key: &str) -> Result<bool, StoreError>;
// store
impl StoreError { pub fn is_disk_full(&self) -> bool }   // SQLITE_FULL, or io raw_os_error 28 / ErrorKind::StorageFull
impl SessionError { pub fn is_disk_full(&self) -> bool } // Store(e) / Event(Store(e)) / Pairing(Store(e))
// capture
PauseReason::DiskFull  // as_str "disk_full"
FrameNotice::DiskFull  // additive variant
// core::reports::cost
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CostTotal { pub usd: f64, pub tokens: i64, pub calls: usize, pub unknown_cost_calls: usize }
pub fn total(store: &Store, from_ms: Millis, to_ms: Millis) -> Result<CostTotal, StoreError>;
```
`validate` messages (inline copy): "10 to 100 percent", "30 to 95", "30 to 300 seconds", "Enter an amount above
$0", "1 to 168 hours", "Name a model" (empty or > 200 bytes). `total` sums `llm_calls` with `created_at` in
`[from, to)`: `usd` over non-NULL `cost_usd`, `tokens` = prompt + completion, `unknown_cost_calls` = rows with
`status = 'ok' AND cost_usd IS NULL`. `FrameNotice::DiskFull` is pushed, once per failure streak and in addition
to the existing notice, wherever `BatchError`, `FrameNotStored` or `FramesLost` is raised from a `StoreError`
for which `is_disk_full()` holds (the session's sink and the frame store's spill and recovery paths).

**Tests:** `settings_default_round_trip_and_unknown_keys` (save → load equal; a stored JSON with an extra key and a
missing key loads with defaults); `settings_validate_bounds` (each bound at its edge and one past);
`unparsable_settings_load_defaults`; `text_settings_set_get_delete`; `disk_full_is_detected_from_sqlite_and_io`
(SQLITE_FULL produced with `PRAGMA max_page_count` on a temp DB, `io::Error::from_raw_os_error(28)`, and a busy
error that is not); `full_database_raises_one_disk_full_notice` (session recording into a temp DB with a tiny
`max_page_count`: two failing frame stores → exactly one `FrameNotice::DiskFull`); `disk_full_pause_reason_round_trips`
(`pause_capture(DiskFull)` shows in `status().capture_paused`, `resume_capture(DiskFull)` clears only it);
`cost_total_sums_known_and_counts_unknown` (three rows in range incl. one `ok` with NULL cost, one out of range).

- [ ] Write the tests (`cargo test -p worklens-core --features tokio`); see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(core): app settings, disk-full detection and cost totals for the desktop`.

### Task 3: Desktop adapters (platform → core, capture, frame keys, LLM)

Spec: Platform trait (171-191), carry-forward S4 final fix wave (map `NoFocus` to `CaptureError::NotFocused`),
S4 Task 1 (F1 parse-failure and lossy-title paths belong to the adapter), S2 Task 8 (`ensure_frame_key`
get-then-set race), handoff item 4 (`HostMessage` → `ExtensionMessage`), session module doc "For S6".

**Files:** modify `apps/desktop/src-tauri/Cargo.toml`; create `apps/desktop/src-tauri/src/{adapter.rs,llm.rs,
settings.rs}`; modify `src/lib.rs` (module declarations).

**Interfaces — consumes:** `worklens_platform::{FocusEvent, HiddenReason, SessionSignal, Platform,
CaptureRequest, CaptureError, ensure_frame_key, SecretItem}`, `worklens_platform::ipc::{HostMessage,
BrowserEvent}` (unix), `worklens_core::{events::{ShellFocus, HiddenReason, SessionSignal},
pairing::{ExtensionMessage, PairingToken}, events::browser::BrowserKind, capture::policy::{Capturer,
CaptureTarget, CapturedImage}, capture::CaptureError, capture::envelope::FrameKey, session::FrameKeySource,
capture::frames::{BatchSender, SummariseSender, OutgoingBatch}, llm::{LlmClient, OpenRouterClient, KeyInfo},
settings::AppSettings}`, Task 2.

**Interfaces — produces:**
```rust
// adapter.rs
pub fn shell_focus(e: &worklens_platform::FocusEvent) -> ShellFocus;            // hidden ⇒ title None, whatever came in
pub fn hidden_reason(r: worklens_platform::HiddenReason) -> core::events::HiddenReason; // OwnApp→SelfApp, HiddenApp→HiddenApp, NoClass→HiddenApp
pub fn session_signal(s: worklens_platform::SessionSignal) -> core::events::SessionSignal; // 1:1 incl. Sleep/Wake
pub fn nothing_focused(ts_ms: Millis) -> ShellFocus;                             // all None, hidden false
#[cfg(unix)] pub fn extension_message(m: &HostMessage) -> Option<ExtensionMessage>;
pub struct PlatformCapturer { /* Arc<dyn Platform>, SettingsHandle */ }
impl PlatformCapturer { pub fn new(platform: Arc<dyn Platform>, settings: SettingsHandle) -> Self }
impl Capturer for PlatformCapturer {}
pub struct KeystoreFrameKeys { /* Arc<dyn Platform>, tokio::sync::Mutex<Option<FrameKey source>> */ }
impl KeystoreFrameKeys { pub fn new(platform: Arc<dyn Platform>) -> Self }
impl FrameKeySource for KeystoreFrameKeys {}
// settings.rs
#[derive(Clone)] pub struct SettingsHandle(Arc<std::sync::RwLock<AppSettings>>);
impl SettingsHandle { pub fn new(s: AppSettings) -> Self; pub fn get(&self) -> AppSettings; pub fn replace(&self, s: AppSettings) }
// llm.rs
pub struct LlmHandle { /* std::sync::RwLock<Option<Arc<dyn LlmClient>>> */ }
impl LlmHandle { pub fn new() -> Self; pub fn set(&self, client: Option<Arc<dyn LlmClient>>); pub fn has_key(&self) -> bool }
impl LlmClient for LlmHandle {}                       // None → Err(LlmError::Unauthorized), no request
pub async fn client_from_keystore(ks: &dyn Keystore) -> Result<Option<Arc<dyn LlmClient>>, KeystoreError>;
pub struct SettingsSender { /* Arc<LlmHandle>, SettingsHandle, Arc<dyn Clock>, Arc<dyn Sleeper>, AtomicBool fallback_once */ }
impl SettingsSender { pub fn new(llm: Arc<LlmHandle>, settings: SettingsHandle, clock: Arc<dyn Clock>, sleeper: Arc<dyn Sleeper>) -> Self;
                      pub fn use_fallback_once(&self) }  // next send puts fallback_models[0] first (S6b "Use fallback model")
impl BatchSender for SettingsSender {}                // builds a SummariseSender from the current settings per send
```
Mapping rules: `extension_message` returns `None` when `profile` is `None`, the token is `None`, or
`PairingToken::parse(token.expose())` (the wire `WireToken`) fails;
`browser = Some(host.browser)`; `Focus(f)` → kind Focus, `url = f.url`, `title = f.title`, `ts_ms = f.ts`;
`Blur(b)` → kind Blur, url/title `None`, `ts_ms = b.ts`. `PlatformCapturer` builds
`CaptureRequest::new(false, scale, quality)?.for_window(target.window_id)` from the current settings, sets
`CapturedImage::window_id` from `CapturedFrame::window_id`, maps `NoFocus` and `Hidden` → `NotFocused`, every
other error → `Capture(e.to_string())`. `KeystoreFrameKeys::frame_key` serialises `ensure_frame_key` under its
mutex and caches the first success (later calls never call the keystore again); an error returns `None`.
F1's malformed-JSON path is already handled in the GNOME client (dropped and warned, no event), and D-Bus
strings are UTF-8, so the adapter maps titles verbatim; this is documented in `adapter.rs`'s module doc.

**Tests:** `shell_focus_maps_every_field`; `hidden_focus_never_carries_a_title` (platform sends hidden + title →
`title == None`, reason mapped); `hidden_reasons_map` (three cases); `session_signals_map_one_to_one` (six);
`extension_message_drops_missing_profile_and_bad_token`; `extension_message_maps_focus_and_blur` (exact
fields); `capturer_targets_the_window_with_current_settings` (FakePlatform records the request: window id 17,
scale/quality from settings changed after construction); `capturer_maps_no_focus_and_hidden_to_not_focused`;
`concurrent_frame_key_requests_create_one_key` (two concurrent calls on an empty `MemoryKeystore` → `set`
called once, both keys equal); `missing_key_answers_unauthorized_without_a_request` (`FakeLlmClient` sees no
request); `sender_uses_the_current_model_and_never_include` (requests carry the model set after construction);
`fallback_once_reorders_one_send` (first send leads with `fallback_models[0]`, the second with `model`).
`FakePlatform` lives in `src/testing.rs` (`#[cfg(test)]`): scripted `events()`/`tray_actions()` via mpsc
senders, recorded `capture_focused` requests with a queued result, recorded `set_tray` states, settable
`Capabilities`, a `MemoryKeystore`, a `relink` counter, queued `pick_window` results.

- [ ] Write the tests (`cargo test -p worklens-desktop`); see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): adapt platform events, capture, keys and the LLM client to core`.

### Task 4: Desktop runtime — launch, AppCore, event pumps, session commands, bridge

Spec: T11a, handoff items 1-5 and 8 (bind the listener, helper flag, resync on Start/Resume, messages,
stale helper, log `buffered`), carry-forward S4 final fix wave (retry spills after open, notices pull-only,
run Stop on its own task, local DayRange), S4 Task 6 (re-announce focus after unlock/active/wake; resync on
resume), Section 2 ExtensionGone/NotPaired/ExtensionTooOld/SchemaTooNew/Migration/StaleSocket rows, notice
primitives "GTK dialogs appear only before the webview exists", state matrix Live Workspace loading
("Connecting extension…" ≤ 2 s), Section 4 "Stop & Summarize double-click", F5 nil/error rows, Section 11 flow
("any state ──extension gone──► Degraded banner (controls disabled except manual tasks and drafts)").

**Files:** create `apps/desktop/src-tauri/src/{core.rs,startup.rs,pumps.rs,ui.rs,error.rs,zone.rs,
notices/mod.rs,commands/mod.rs,commands/session.rs}`; modify `src/testing.rs` (add `TestCore`), `src/lib.rs`, `tauri.conf.json`
(main window `"create": false`), `capabilities/default.json`; create `apps/desktop/src/ipc/{bridge.ts,types.ts,
commands.ts}`, `apps/desktop/src/state/{session.ts,pairing.ts}`, `apps/desktop/src/test/bridge-mock.ts`,
`apps/desktop/src/copy.ts`; tests beside them.

**Interfaces — consumes:** Tasks 1-3; `worklens_core::session::{Session, SessionDeps, Pass2Deps, CancelToken,
SummaryOutcome, SessionStatus, Phase, LaunchRecovery}`, `worklens_core::{pairing, store::Store,
time::{Clock, SystemClock, DayRange}, llm::{RetryPolicy, TokioSleeper}}`, `worklens_platform::ipc::{IpcListener,
IpcEvent, IpcError, RejectReason}`, `worklens_platform_linux_gnome::{GnomeConfig, GnomePlatform}`.

**Interfaces — produces (S6b builds on all of these):**
```rust
// ui.rs — every Rust→webview message; TauriSink emits `name()` with the payload; tests use RecordingSink
pub enum UiEvent { Session(SessionView), Notice(NoticeChange), Pairing(PairingState), Summary(SummaryEvent),
                   Toast(String), CloseRequested(&'static str /* the phase */), WindowHidden(bool) }
impl UiEvent { pub fn name(&self) -> &'static str } // "session" "notice" "pairing" "summary" "toast" "close-requested" "window-hidden"
pub trait UiSink: Send + Sync { fn emit(&self, event: UiEvent); }
#[derive(Serialize, Clone, Debug, PartialEq)] #[serde(rename_all = "camelCase")]
pub struct SessionView { pub rev: u64, pub phase: &'static str, pub session_id: Option<i64>, pub started_at_ms: Option<i64>,
    pub paused_until_ms: Option<i64>, pub away: Option<&'static str>, pub capture_paused: Vec<&'static str>,
    pub degraded: bool, pub linking: bool }
#[derive(Serialize, Clone, Debug, PartialEq)] #[serde(rename_all = "camelCase")]
pub struct ProfileView { pub id: i64, pub browser: String, pub name: String, pub first_seen_ms: i64,
    pub supersedes: Option<i64>, pub supported: bool }   // supersedes = pairing::superseded_by; supported = browser_family(browser).is_some()
#[derive(Serialize, Clone, Debug, PartialEq)] #[serde(rename_all = "camelCase")]
pub struct PairingState { pub version: u64, pub pending: Vec<ProfileView>, pub approved: Vec<ProfileView>,
    pub ignored: Vec<ProfileView>, pub connected_browsers: Vec<String>, pub wrong_browser: Vec<String> }
#[derive(Serialize, Clone, Debug, PartialEq)] #[serde(rename_all = "camelCase")]
pub struct SummaryEvent { pub source: &'static str /* "stop" | "regenerate" */, pub outcome: &'static str /* drafted|nothing|failed|cancelled */,
    pub draft_id: Option<i64>, pub error: Option<&'static str> /* LlmError code, e.g. "unauthorized" */ }
#[derive(Serialize, Clone, Debug, PartialEq)] #[serde(rename_all = "camelCase")]
pub struct HeaderInfo { pub cost_today_usd: f64, pub tokens_today: i64, pub unknown_cost_calls: usize, pub today: String /* YYYY-MM-DD */ }
// error.rs
#[derive(Serialize, Debug, Clone, PartialEq)] pub struct CommandError { pub code: &'static str, pub message: String }
// codes: invalid_transition, degraded, store, disk_full, pairing, keystore, platform, validation, clipboard, io, internal;
// From<SessionError>, From<SettingsError>; message is fixed copy, never titles/URLs/tokens.
// zone.rs
pub enum Zone { Local, Fixed(chrono::FixedOffset) }
impl Zone { pub fn today(&self, now_ms: Millis) -> DayRange; pub fn day(&self, date: NaiveDate) -> DayRange; pub fn hhmm(&self, ms: Millis) -> String }
// notices/mod.rs (sources and commands arrive in Task 5)
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)] #[serde(rename_all = "snake_case")]
pub enum Condition { Picking, KeystoreLocked, DiskFull, Extension, HelperOutdated, ApiKey, CreditsExhausted,
                     SpendingCap, FramesWaiting, CaptureCap, FramesLost }   // declaration order = priority (R19 + picking first)
#[derive(Serialize, Clone, Debug, PartialEq)] #[serde(tag = "kind", rename_all = "camelCase")]
pub enum NoticePayload { None, Extension { state: &'static str /* gone|not_paired|too_old|unsupported */, need: Option<u32>, found: Option<u32> },
    ApiKey { state: &'static str /* missing|rejected */ }, FramesWaiting { count: usize },
    FramesLost { from: String, to: String, cause: &'static str /* crash|encryption */ } }
#[derive(Serialize, Clone, Debug, PartialEq)] pub struct NoticeChange { pub seq: u64, pub id: Condition, pub active: bool, pub payload: NoticePayload }
#[derive(Serialize, Clone, Debug, PartialEq)] pub struct NoticeSnapshot { pub seq: u64, pub active: Vec<NoticeChange> }
pub struct NoticeCenter;   // impl: new(ui: Arc<dyn UiSink>); set(&self, Condition, NoticePayload) -> bool; clear(&self, Condition) -> bool;
                           // is_active(&self, Condition) -> bool; snapshot(&self) -> NoticeSnapshot
// core.rs
pub trait HostLink: Send + Sync { fn request_resync(&self); }     // IpcListener in production
pub struct CoreParts { pub store: Store, pub platform: Arc<dyn Platform>, pub ui: Arc<dyn UiSink>, pub clock: Arc<dyn Clock>,
    pub sleeper: Arc<dyn Sleeper>, pub llm: Arc<LlmHandle>, pub settings: AppSettings, pub zone: Zone, pub host_link: Option<Arc<dyn HostLink>> }
pub struct AppCore { pub session: Arc<Session>, pub platform: Arc<dyn Platform>, pub notices: Arc<NoticeCenter>, pub ui: Arc<dyn UiSink>,
    pub settings: SettingsHandle, pub llm: Arc<LlmHandle>, pub sender: Arc<SettingsSender>, pub clock: Arc<dyn Clock>, pub zone: Zone,
    pub host_link: Option<Arc<dyn HostLink>>, /* private: status cache, helper connections, last focus, stop task, quitting */ }
impl AppCore {
    pub fn new(parts: CoreParts) -> Result<(Arc<AppCore>, LaunchRecovery), StartupFailure>; // Session::open inside; LaunchRecovery is Copy
    pub async fn refresh_status(&self) -> SessionView;   // reads session.status(), bumps rev when changed, emits UiEvent::Session
    pub fn cached_status(&self) -> SessionView;          // synchronous, for the close router and tray
    pub fn cached_phase(&self) -> Phase;                 // the same cache as a core Phase
    pub async fn emit_pairing(&self) -> Result<PairingState, CommandError>; // re-reads lists, bumps version, emits
    pub async fn save_settings(&self, f: impl FnOnce(&mut AppSettings)) -> Result<AppSettings, CommandError>;
    pub async fn pass2_deps(&self, day: DayRange, cancel: CancelToken) -> Pass2Deps; // client = llm handle, RetryPolicy::default(), model/fallbacks/never_include from settings
                                                     // (async so S6b can read the day's stored Yesterday's Ref override here)
}
// startup.rs
pub enum StartupFailure { AlreadyRunning, SchemaTooNew { supported: i64 }, Migration, Other(String) }
impl StartupFailure { pub fn copy(&self) -> String; pub fn exit_code(&self) -> i32 } // copies: "WorkLens is already running." (exit 0),
     // "Update WorkLens or restore worklens.db.bak-{supported}", "Upgrade failed; database restored", "WorkLens couldn't start: {Other}" (exit 1)
pub fn data_dir(xdg_data_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf>; // <base>/worklens
pub fn open_store(path: &Path) -> Result<Store, StartupFailure>;
// pumps.rs
pub async fn run_platform_events(core: Arc<AppCore>, events: BoxStream<'static, PlatformEvent>);
#[cfg(unix)] pub async fn run_ipc(core: Arc<AppCore>, incoming: BoxStream<'static, IpcEvent>);
pub async fn run_poll(core: Arc<AppCore>);   // every 2 s: drain take_notices (Task 4 logs each at debug; Task 5 maps them), refresh_status
// commands/session.rs (handlers; Tauri wrappers of the same names in commands/mod.rs)
pub async fn get_status(core: &AppCore) -> Result<SessionView, CommandError>;
pub async fn start_session(core: &AppCore) -> Result<SessionView, CommandError>;
pub async fn pause_session(core: &AppCore, until_ms: Option<i64>) -> Result<SessionView, CommandError>;
pub async fn resume_session(core: &AppCore) -> Result<SessionView, CommandError>;
pub async fn stop_and_summarize(core: &Arc<AppCore>) -> Result<SessionView, CommandError>;
pub async fn cancel_summary(core: &AppCore) -> Result<(), CommandError>;
pub async fn get_header(core: &AppCore) -> Result<HeaderInfo, CommandError>;
pub async fn get_pairing_state(core: &AppCore) -> Result<PairingState, CommandError>;
pub fn handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static; // generate_handler![..]; later tasks append
```
```ts
// src/ipc/bridge.ts — the only module that imports @tauri-apps/api/core or /event
export function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
export function subscribe<T>(event: string, handler: (payload: T) => void): Promise<() => void>;
// src/ipc/types.ts mirrors the Rust DTOs exactly (camelCase): Phase, SessionView, CapturePauseReason
// ("keystore_locked"|"spending_cap"|"key_missing"|"key_rejected"|"disk_full"), ConditionId, NoticePayload,
// NoticeChange, NoticeSnapshot, ProfileView, PairingState, SummaryEvent, HeaderInfo, CommandError, LinkId.
// src/ipc/commands.ts: getStatus, startSession, pauseSession(untilMs: number | null), resumeSession,
// stopAndSummarize, cancelSummary, getHeader, getPairingState (Task 5 adds getNotices, dismissNotice,
// noticeAction, discardSpilled, openLink; Task 9 adds quitApp).
// src/state/session.ts: export function useSessionView(): SessionView | null;   // subscribe("session") then getStatus; keeps the higher rev
// src/state/pairing.ts: export function usePairingState(): PairingState | null; // subscribe("pairing") then getPairingState; keeps the higher version
// src/test/bridge-mock.ts: export function installBridgeMock(): BridgeMock
//   interface BridgeMock { handle(cmd: string, fn: (args?: any) => unknown): void; emit(event: string, payload: unknown): void;
//                          calls: { cmd: string; args?: unknown }[]; reset(): void }   // used with vi.mock("../ipc/bridge")
```
**Behaviour:**
- Launch order (`startup::setup`, Tauri `setup` hook, inside `tauri::async_runtime::block_on`): (1) bind
  `IpcListener` in `$XDG_RUNTIME_DIR` first — it is the single-instance lock; `AlreadyRunning` →
  `StartupFailure::AlreadyRunning`; `XDG_RUNTIME_DIR` unset or `UnsafeDir` → warn and run without a listener
  (browser windows stay `helper_offline`); (2) `open_store(data_dir/worklens.db)`; (3) platform:
  `GnomeConfig::session_default()` + `GnomePlatform::connect` on Linux, `NullPlatform` on failure and on other
  OSes; (4) settings, `client_from_keystore`; (5) `AppCore::new`; (6) `session.retry_spilled(RetryScope::Failed)`
  once; (7) spawn the pumps and the tray/poll tasks; (8) build the main window with
  `WebviewWindowBuilder::from_config`. Any `StartupFailure` shows `app.dialog().message(copy)` (non-blocking
  `show`, whose callback calls `exit(code)`) and never builds the webview.
- Platform pump: `Focus` → `session.on_focus(shell_focus)`, remembered as the last focus; `Session(s)` →
  `on_session_signal(session_signal(s), now)`; after `Unlocked`, `Active` or `Wake` it re-sends the last focus
  dated now and calls `request_resync()`; `ExtensionGone` → `on_focus(nothing_focused(now))`, `degraded = true`,
  notice `Extension{gone}`; `Link(Paired)` → clear `Extension`, recompute `degraded` from `capabilities()`,
  replay the last focus; `Link(NotPaired)` → `Extension{not_paired}`; `Link(TooOld{need,found})` →
  `Extension{too_old}`; `NullPlatform` (no `capture` capability at launch) → `Extension{unsupported}`.
  `linking` is true from launch until the first `Link`/`ExtensionGone` or 2 s, whichever first. A session error
  that `is_disk_full()` sets `DiskFull` (Task 5 adds the pause); other errors log their code only.
- IPC pump (single consumer, per handoff): `Connected` inserts `conn → host.browser` and logs `buffered` at
  info; `Disconnected` removes it; after each change `set_helper_connected(!live.is_empty())` before the next
  message, then `emit_pairing`. `host_version != env!("CARGO_PKG_VERSION")` or `Rejected{Protocol}` sets
  `HelperOutdated` (deduplicated); a `Connected` with the matching version clears it. `Message` →
  `extension_message` → `on_extension`; `PairingRequest` → `emit_pairing`; `WrongBrowser{profile}` adds the name
  to `wrong_browser` (set, max 20) and emits.
- Commands: `start_session` refuses with code `degraded` while `capabilities().focus` is false, then
  `start()`, `request_resync()`, refresh. `resume_session` resumes then resyncs. `stop_and_summarize` checks the
  phase is recording or paused (else `invalid_transition`), sets the cached phase to summarizing, stores a fresh
  `CancelToken`, spawns `session.stop_and_summarize(core.pass2_deps(today, token))` on its own task and returns;
  the task emits `Summary{source:"stop"}` and refreshes status (`Drafted` → drafted + draft id, `NothingRecorded`
  → nothing, `Failed(e)` → failed + `e` code, `Cancelled` → cancelled). `cancel_summary` cancels the stored
  token. `get_header` = `reports::cost::total` over today's `DayRange`.

**Tests (Rust, `testing.rs` harness `TestCore::build()` → core + FakePlatform + RecordingSink + FakeLlmClient +
FakeClock/FakeTimer + FakeHostLink):** `focus_events_reach_the_session` (row with title while recording);
`unlock_active_and_wake_replay_the_last_focus_and_resync` (three cases, `FakeHostLink` count +1 each);
`wake_replays_the_last_focus` (Review Focus 3: timed pause past due across Sleep/Wake → recording, open row
dated at wake); `extension_gone_then_back_closes_then_replays_focus` (Review Focus 2: open row closed at gone
time, `Extension{gone}` then cleared, new row after `Link(Paired)`); `link_states_map_to_extension_notices`;
`null_platform_is_degraded_and_start_is_refused`; `ipc_connections_drive_helper_connected` (two conns, one
leaves → still connected; both leave → `helper_offline` for the next browser window);
`unknown_token_emits_pairing_state` (pending list has the profile, no token field in the JSON);
`stale_host_version_sets_helper_outdated_and_matching_hello_clears`; `start_and_resume_request_resync`;
`stop_runs_on_its_own_task_and_reports_nothing_recorded`; `double_stop_is_invalid_transition`;
`cancel_summary_cancels_the_running_stop` (FakeLlm never answers → cancelled);
`launch_retries_failed_spills_once`; `second_instance_exits_before_opening_the_store` (Review Focus 1: bind
twice in a temp runtime dir → `AlreadyRunning`, the DB file is not created); `schema_too_new_and_failed_migration_copies`;
`no_runtime_dir_runs_without_a_listener`; `dto_json_never_carries_tokens_or_urls` (serialised `PairingState`,
`SessionView`, `SummaryEvent` contain no `token`, `url` or `sha` keys).
**Tests (vitest):** `useSessionView subscribes before it snapshots` (subscribe call precedes `get_status`);
`a newer event beats an older snapshot` and `a newer snapshot beats an older event` (rev rule); the same two
for `usePairingState` with `version`; `commands.ts wrappers call the snake_case command names`.

- [ ] Write the tests; run `cargo test -p worklens-desktop` and `npm test`; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): launch, session wiring and the webview bridge`.

### Task 5: Notice sources and notice commands

Spec: notice primitives with D3's source/clear table and R19's order (467-496), D10/R21 (key missing/rejected
pause capture and auto-resume), state matrix crash row ("Frames from 10:12–10:40 were lost; your events were
kept" [Dismiss]), Section 2 rows Keystore/CapReached/MemoryCap/Crypto/Io/Timeout/Unauthorized/NoCredits,
keystore retry every 30 s (212-215), carry-forward S4 final fix wave (notices pull-only; retry on network return).

**Files:** create `apps/desktop/src-tauri/src/notices/{sources.rs,map.rs,disk.rs}`,
`apps/desktop/src-tauri/src/commands/notices.rs`; modify `notices/mod.rs`, `pumps.rs`, `core.rs`,
`commands/mod.rs`, `apps/desktop/src/ipc/{commands.ts,types.ts}`.

**Interfaces — produces:**
```rust
pub fn map_frame_notice(core: &AppCore, n: &FrameNotice);   // called by run_poll for each take_notices() item
pub trait DiskProbe: Send + Sync { fn free_bytes(&self, path: &Path) -> std::io::Result<u64>; }
pub struct StatvfsProbe;                                    // rustix::fs::statvfs: f_bavail * f_frsize (unix); Err(Unsupported) elsewhere
pub const DISK_CLEAR_BYTES: u64 = 200 * 1024 * 1024;
pub const PROBE_INTERVAL: Duration = Duration::from_secs(30);
pub const SPILL_RETRY_INTERVAL: Duration = Duration::from_secs(600);
pub async fn run_keystore_probe(core: Arc<AppCore>);   // every 30 s while KeystoreLocked is active
pub async fn run_disk_recheck(core: Arc<AppCore>, probe: Arc<dyn DiskProbe>, db_dir: PathBuf); // every 30 s while DiskFull is active
pub async fn launch_checks(core: &AppCore, recovery: &LaunchRecovery);
// commands/notices.rs
pub async fn get_notices(core: &AppCore) -> Result<NoticeSnapshot, CommandError>;
pub async fn dismiss_notice(core: &AppCore, id: Condition) -> Result<(), CommandError>;   // FramesLost only, else code validation
pub async fn notice_action(core: &AppCore, id: Condition) -> Result<(), CommandError>;    // the bar's one action
pub async fn discard_spilled(core: &AppCore) -> Result<usize, CommandError>;
#[derive(Deserialize, Clone, Copy)] #[serde(rename_all = "snake_case")] pub enum LinkId { OpenrouterCredits, OpenrouterKeys, ExtensionRelease }
pub async fn open_link(app: &tauri::AppHandle, id: LinkId) -> Result<(), CommandError>;  // fixed URLs only, via tauri-plugin-opener
```
Fixed URLs: `https://openrouter.ai/settings/credits`, `https://openrouter.ai/settings/keys`,
`https://github.com/nadelacruz-00/work-lens/releases/latest`. Sources and clears:
| Condition | Set | Clear |
|---|---|---|
| KeystoreLocked | launch probe `keystore.get(FrameKey)` → `Unavailable`, or `status().capture_paused` contains `keystore_locked`; also `pause_capture(KeystoreLocked)` | probe succeeds → clear + `resume_capture(KeystoreLocked)` |
| DiskFull | `FrameNotice::DiskFull` or a disk-full session error → also `pause_capture(DiskFull)` | re-check ≥ `DISK_CLEAR_BYTES` free on the DB's filesystem, or a `FrameNotice::Spilled` (a write succeeded) → clear + `resume_capture(DiskFull)`; probe error keeps it |
| ApiKey{missing} | launch: keystore has no `OpenRouterApiKey` → also `pause_capture(KeyMissing)` | S6b saves a key |
| ApiKey{rejected} / CreditsExhausted | `SummarisingStopped{Unauthorized}` / `{NoCredits}`, or a Stop `Failed(Unauthorized/NoCredits)` | S6b Test key success, or a Stop that returns `Drafted` → clear both + `resume_capture(KeyRejected)` |
| FramesWaiting{count} | `spilled_count() > 0` on each poll | count 0 |
| CaptureCap | `Capture{error: CapReached{scope: Session}}` (event caps are diagnostics only) | next `start_session` |
| FramesLost | launch `recovery.lost_frames` (cause crash, `from`/`to` = `zone.hhmm`), `FramesLost{..}` notice (cause encryption, `from = to` = now) | `dismiss_notice` |
Spilled-frame retry: once at launch (Task 4) and every `SPILL_RETRY_INTERVAL` while `FramesWaiting` is active and
the phase is not summarizing (the "network return" trigger, without a network monitor). `notice_action`:
KeystoreLocked → probe now; DiskFull → re-check now; Extension → `platform.relink()`; FramesWaiting →
`retry_spilled(FailedAndPermanent)`; others → validation error. Every set/clear goes through `NoticeCenter`,
which deduplicates identical payloads and bumps `seq` for each emitted change.

**Tests:** `keystore_locked_pauses_then_probe_clears_and_resumes` (`MemoryKeystore` toggled unavailable →
available; FakeTimer advanced 30 s); `disk_full_pauses_capture_and_recheck_clears_at_200_mib` (fake probe 199 MiB
keeps, 200 MiB clears, error keeps); `a_spill_after_disk_full_clears_it`; `missing_api_key_pauses_capture_at_launch`;
`unauthorized_and_no_credits_set_their_conditions`; `drafted_stop_clears_key_conditions_and_resumes`;
`frames_waiting_tracks_spilled_count`; `session_cap_sets_capture_cap_event_cap_does_not`;
`capture_cap_clears_on_next_start`; `lost_frames_at_launch_use_an_en_dash_range` (`from`/`to` "10:12"/"10:40");
`only_frames_lost_is_dismissable`; `notice_actions_dispatch` (relink counter, retry scope);
`identical_set_is_not_re_emitted_and_seq_increases`; `open_link_accepts_only_known_ids` (serde rejects
`"https://example.org"`).

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): notice sources, clear triggers and notice commands`.

### Task 6: Design system — tokens, motion, fonts and the primitives

Spec: design system reference (566-594, token block and component inventory), D4/R4 + OV11 (ink variants,
pairs manifest), D12/R13 (motion, reduced motion, pulse off while hidden), D7 (light only), eng review 2 D1 (one
stylesheet), T33 verify line.

**Files:** rewrite `apps/desktop/src/styles/theme.css`; create `src/styles/theme.pairs.json`,
`src/styles/theme.test.ts`, `src/source-rules.test.ts`, `src/components/primitives/{PillButton,Segmented,
CircularCheckbox,Chip,SurfaceCard,TextField,StatusDot}.tsx` (+ `primitives.test.tsx`),
`src/hooks/{usePulseAllowed.ts,useMediaQuery.ts}`; modify `src/main.tsx` (font imports), `package.json`.

**Interfaces — produces:**
- CSS custom properties in a Tailwind 4 `@theme` block (so utilities like `bg-canvas`, `text-muted`,
  `text-accent-ink` exist): `--color-canvas`, `--color-surface`, `--color-hairline`, `--color-text`,
  `--color-muted`, `--color-placeholder`, `--color-accent`, `--color-accent-ink`, `--color-sage`,
  `--color-sage-ink`, `--color-marigold`, `--color-marigold-surface`, `--color-coral`, `--color-coral-ink`,
  `--color-coral-surface`, `--radius-surface: 16px`, `--radius-input: 12px`, `--font-serif`, `--font-sans`,
  `--font-mono`, `--shadow-float`. Utility classes: `wl-focus` (the focus ring via `:focus-visible`),
  `wl-breathe` (keyframes `wl-breathe`), `wl-reveal` (uses `--wl-stagger` index × 40 ms), `wl-toast-in`,
  `wl-fade`; a `@media (prefers-reduced-motion: reduce)` block neutralising them as Global Constraints say.
- `theme.pairs.json`: `[{ "fg": token, "bg": token, "role": "text" | "non-text" | "exempt", "reason"?: string }]`
  with text pairs text/muted/accent-ink/sage-ink/coral-ink on canvas and surface, text on accent, text on
  marigold-surface, text on coral-surface, coral-ink on coral-surface; non-text accent (focus ring) on canvas and
  surface, sage and coral dots on canvas; exempt placeholder on canvas, hairline on canvas, marigold on canvas
  (each with a reason).
- Components (all apply `wl-focus`; props typed): `PillButton({variant: "primary"|"secondary"|"quiet", ...button
  props})`; `Segmented<T extends string>({label, options: {value: T, label: string}[], value, onChange})`
  (`role=radiogroup`, items `role=radio` with `aria-checked`, roving tabindex, Arrow Left/Right/Up/Down);
  `CircularCheckbox({checked, onChange, label})` (`role=checkbox`, Space toggles); `Badge({count})` (circle,
  `aria-label` "{count} pending"); `Chip({tone:
  "neutral"|"sage"|"marigold"|"coral", children, onClick?})`; `SurfaceCard({title?, children})`;
  `TextField({label, value, onChange, error?, ...input props})` (error line in coral-ink, `aria-describedby`);
  `StatusDot({tone, pulse: boolean})` (adds `wl-breathe` only when `pulse && usePulseAllowed()`).
- `usePulseAllowed(): boolean` — false while `document.hidden`, while the last `window-hidden` event (a bare bool payload, as Rust emits it) said
  hidden, or under `prefers-reduced-motion: reduce`. `useMediaQuery(query: string): boolean`.

**Decision recorded here:** the status-bar "marigold surface" and "coral surface" are the tints
`#fdf0e3`/`#fbe3e2` with `#231f20` text (14.55:1 / 13.34:1) because `#231f20` on full coral is 4.11:1; full hues
stay for dots and the bar's 4 px leading rule. The OV11 rule "placeholder-on-canvas listed as non-text, non-text
≥ 3:1" cannot hold (2.64:1), so such pairs are role `exempt` with a reason and the test asserts an exempt pair
is never a `text` role elsewhere.

**Tests:** `theme.test.ts` — parses `theme.css` custom properties, asserts every token above exists with the
exact hex, every `text` pair ≥ 4.5:1, every `non-text` pair ≥ 3:1, every `exempt` pair has a non-empty reason;
`source-rules.test.ts` — no hex colour literal in any file under `src/` except `theme.css` and
`theme.pairs.json` (replaces stylelint; no new toolchain), and no `dangerouslySetInnerHTML` anywhere;
`primitives.test.tsx` — Segmented arrow keys move selection and focus (radiogroup/radio roles),
CircularCheckbox role and Space, TextField error wiring (`aria-invalid`, describedby), every primitive renders
with `wl-focus`, `StatusDot` pulse removed under reduced motion, removed when `document.hidden` (dispatch
`visibilitychange`), removed after a mocked `window-hidden` with payload `true`, restored after `false`.

- [ ] Write the tests; `npm test`; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): Warm Citrus tokens, motion rules and component primitives`.

### Task 7: Notices frontend — reducer, status bar, toasts, modal

Spec: notice primitives (467-496), R16 (subscribe before snapshot; converge in both orders), R19 (priority),
eng review 2 test review additions (third toast evicts the oldest; a second modal waits), state matrix copy,
layout/keyboard roles (status bar `role=status`, modal `role=dialog` with focus trapped and returned),
Section 2 USER SEES column.

**Files:** create `apps/desktop/src/notices/{reducer.ts,conditions.ts,section2.ts,NoticeHost.tsx}` with
`reducer.test.ts`, `NoticeHost.test.tsx`, `section2.test.ts`; modify `src/copy.ts`, `src/App.tsx`.

**Interfaces — consumes:** Task 4 types/bridge, Task 5 commands, Task 6 primitives.
**Interfaces — produces:**
```ts
export const CONDITION_ORDER: ConditionId[]; // picking, keystore_locked, disk_full, extension, helper_outdated, api_key,
                                             // credits_exhausted, spending_cap, frames_waiting, capture_cap, frames_lost
export interface NoticeState { seq: Partial<Record<ConditionId, number>>; active: Partial<Record<ConditionId, NoticePayload>>;
  toasts: { id: number; text: string }[]; modals: ModalRequest[] }
export interface ModalRequest { id: number; title: string; body?: string; confirmLabel: string; cancelLabel: string; tone?: "coral" }
export type NoticeAction = { type: "notice"; change: NoticeChange } | { type: "snapshot"; snapshot: NoticeSnapshot }
  | { type: "toast"; id: number; text: string } | { type: "toastExpired"; id: number }
  | { type: "modalOpen"; request: ModalRequest } | { type: "modalClose"; id: number };
export function noticeReducer(state: NoticeState, action: NoticeAction): NoticeState;
export function topCondition(state: NoticeState): { id: ConditionId; payload: NoticePayload } | null;
export function conditionView(id: ConditionId, payload: NoticePayload): { text: string; tone: "marigold" | "coral";
  action?: { label: string; run: "notice_action" | "dismiss" | "open_settings" | "open_link" | "go_costs"; target?: string } };
export function NoticeHost(props: { children: React.ReactNode }): JSX.Element;
export function useToast(): { push(text: string): void };
export function useModal(): { confirm(request: Omit<ModalRequest, "id">): Promise<boolean> };
export function useCommand(): <T>(p: Promise<T>) => Promise<T | undefined>; // Section 2 catch-all: a rejected command toasts
  // "{message} ({code})"; `invalid_transition` is ignored (the UI already disables it) and `validation` is rethrown for inline display
```
Reducer rules: a change or snapshot entry applies only when its `seq` is greater than the stored `seq` for that
condition (a snapshot's entries carry their own seq; a condition absent from a snapshot is cleared only when
the snapshot's global `seq` is greater than the stored one); toasts keep at most 2 (a third evicts the oldest)
and expire after 4000 ms; modals queue, one shown at a time. Copy and tone (coral for keystore_locked,
disk_full, frames_lost; marigold otherwise):
- picking "Pick a window on screen…"; keystore_locked "Keystore locked; capture paused" [Retry]; disk_full "Disk
  full; capture paused" [Retry]; extension gone "Extension not running", not_paired "Pairing failed; reinstall
  extension" [Re-pair], too_old "Update the WorkLens extension (need interface {need})", unsupported "Degraded:
  no window hook. Install the WorkLens extension"; helper_outdated "Browser helper outdated" [Open Settings →
  browser-helper]; api_key missing "API key missing · capture paused" / rejected "API key rejected · capture
  paused" [Open Settings → openrouter]; credits_exhausted "OpenRouter credits exhausted · capture paused" [Open
  OpenRouter → openrouter_credits]; spending_cap "Spending cap reached · recording paused" [Raise cap → costs];
  frames_waiting "{count} frames waiting encrypted" (1 → "1 frame waiting encrypted") [Retry]; capture_cap
  "Capture cap reached"; frames_lost crash "Frames from {from}–{to} were lost; your events were kept" /
  encryption "Frames from {from} lost (encryption error)" [Dismiss].
- `section2.ts` exports `SECTION2_ROWS: { error: string; primitive: "status" | "toast" | "modal" | "inline" |
  "feed" | "gtk" | "none"; condition?: ConditionId }[]`, one per Section 2 error class (29 rows; TrayError::NoHost
  maps to `status`/`extension` since D8 made "no tray" the Degraded state; ClipboardError and BufferFull/AppAbsent
  are `inline`; ModelUnavailable, Refusal/Empty and GateDenied are `feed` (S6b's failed-batch notice and hidden rows); SchemaTooNew/Migration are `gtk`;
  catch-all is `toast`).
- NoticeHost subscribes to `notice`, `toast` (pushes a toast) and only then calls `getNotices`; renders the
  status bar directly under the header (full width, `role=status`, `aria-live=polite`, 4 px leading rule in the
  full hue, tint surface, one action button), the toast region bottom-left (stack of 2, `wl-toast-in`), and the
  modal (`role=dialog`, `aria-modal=true`, labelled by its title, focus trapped, Esc = cancel, focus returned to
  the opener on close, `--shadow-float`).

**Tests:** `reducer.test.ts`: `priority picks the higher of two active conditions`; one test per condition's
clear; `a_clear_that_beats_the_snapshot_wins` (Review Focus 5: event clear seq 7 then snapshot seq 6 with it
active → inactive); `subscribe→snapshot→event and subscribe→event→snapshot converge` (deep-equal states);
`a third toast evicts the oldest`; `a second modal waits until the first closes`; `useCommand toasts message and code, ignores invalid_transition,
rethrows validation`. `NoticeHost.test.tsx`:
listen before `get_notices`; bar shows top condition with its copy and role; action dispatch per run kind
(mocked commands called with the condition id); toast disappears after 4 s (fake timers); modal traps Tab,
Esc resolves false and returns focus. `section2.test.ts`: 29 rows, each exactly one primitive, every `status`
row's condition is in `CONDITION_ORDER`, every condition has copy in `copy.ts`.

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): status bar, toasts and modal with a converging notice reducer`.

### Task 8: Shell — sidebar and rail, breakpoints, shortcuts, Settings sheet frame

Spec: information architecture (441-465: sidebar 240 + four views + user chip; Settings sheet with four ordered
sections and anchors), layout and keyboard (626-637), D5/R5 (matchMedia tests at 1440/1150/1024 + floor config
test), D1 (Shell owns rail and shortcuts as one keydown table), Section 4 "switch view during summarizing".

**Files:** create `apps/desktop/src/layout/{Shell.tsx,Shell.test.tsx,nav.ts,shortcuts.ts}`,
`src/components/SettingsSheet.tsx` (+ test), `src/settings/registry.tsx`, `src/views/{LiveWorkspace,Privacy,
Costs,Calendar}.tsx` (placeholders: an `<h1>` with the view name), `src/config.test.ts`; modify `src/App.tsx`,
`src/copy.ts`.

**Interfaces — produces:**
```ts
export type ViewId = "live" | "privacy" | "costs" | "calendar";
export type SettingsAnchor = "openrouter" | "browser-helper" | "capture" | "diagnostics";
export type LayoutMode = "full" | "rail" | "stacked";
export function layoutMode(): LayoutMode;  // via useMediaQuery("(max-width: 1199px)") / ("(max-width: 1099px)")
export function useNav(): { view: ViewId; anchor: string | null; go(view: ViewId, anchor?: string): void;
  openSettings(anchor?: SettingsAnchor): void; closeSettings(): void; settingsOpen: boolean; mode: LayoutMode };
export function useShortcut(id: "copyForEmail", handler: (() => void) | null): void; // the one shortcut S6b registers
export const SHORTCUTS: { keys: string; action: string }[]; // Ctrl+Shift+S startStop, Ctrl+Shift+C copyForEmail, Ctrl+, settings,
                                                             // Ctrl+1..4 views, Ctrl+W close, Escape dismiss
// settings/registry.tsx — S6b replaces each placeholder body
export const settingsSections: Record<SettingsAnchor, { title: string; body: React.ReactNode }>;
// titles: "OpenRouter", "Browser helper", "Capture", "Diagnostics"; DOM ids `settings-<anchor>`
```
Behaviour: sidebar items Live Workspace, Privacy, Costs, Calendar (in that order) with Ctrl+1..4, and a user chip
showing "WorkLens {version}" (no personal data; decision: the Stitch avatar chip carries no identity in V2.0);
`rail` mode renders 56 px icon buttons with tooltips (`aria-label` = view name) and the same focus ring;
`stacked` sets `data-layout="stacked"` on the main region for S6b's grids. `startStop`: idle → `startSession`,
recording/paused → `stopAndSummarize`, summarizing → nothing. `close` → `getCurrentWindow().close()` (never
hide). Escape closes the sheet when no modal is open. The Privacy item carries a circular badge with the number of
profiles asking to pair (`usePairingState().pending.length`, hidden at 0; IA "pending-profile badge"). The Settings sheet is a full-height right-side panel
(`role=dialog`, `aria-modal`, focus trapped, returned on close), sections in the order above; `openSettings(a)`
scrolls `#settings-a` into view and focuses its heading. App tree: `NoticeHost` > `Shell` > Header slot (Task 9)
+ status bar + current view + `SettingsSheet`.

**Tests:** `Shell.test.tsx` with a mocked `matchMedia`: `full at 1440`, `rail at 1150`, `stacked at 1024`;
`Ctrl+1..4 switch views`; `Ctrl+Shift+S starts when idle and stops when recording` (mock calls);
`Ctrl+, opens Settings and Escape closes it`; `the Privacy item shows the pending-profile badge`; `Ctrl+W calls close, not hide` (mocked
`@tauri-apps/api/window`); `a registered copyForEmail handler runs on Ctrl+Shift+C and an unregistered one does
nothing`; `the view survives a phase change` (summarizing event while on Costs keeps Costs);
`SettingsSheet.test.tsx`: four sections in order with ids, `openSettings("capture")` focuses its heading, focus
returns on close; `config.test.ts`: `tauri.conf.json` main window has `minWidth: 1024`, `minHeight: 700`.

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): responsive shell, keyboard table and the Settings sheet frame`.

### Task 9: Window chrome, close routing, tray and the manual checklist

Spec: window chrome D13 + R10 (+ OV9 summarizing) (595-606), CEO D12 (hide while recording/paused/uploading,
quit when idle, prompt without a tray host, first-time toast), tray D8/R17 (607-617; menu labels and four
states), state matrix "window close while recording" row, T31 verify line, R13 (pulse off while hidden),
Section 2 TrayError row (superseded by D8), carry-forward S3 Task 2 (own-app wm_class check) and S3 Task 5
(panel/SetStatus only run against the fake), handoff item 9 (browser latency procedure).

**Files:** create `apps/desktop/src-tauri/src/{window.rs,tray.rs}`, `apps/desktop/src/components/{Header.tsx,
WindowEdges.tsx,StatusPill.tsx,CostPill.tsx}` (+ `Header.test.tsx`), `docs/probes/desktop-manual.md`; modify
`tauri.conf.json` (`"decorations": false`), `capabilities/default.json` (`core:window:allow-close`,
`allow-minimize`, `allow-toggle-maximize`, `allow-start-dragging`, `allow-start-resize-dragging`), `lib.rs`
(`on_window_event`, `RunEvent::ExitRequested`), `pumps.rs`, `commands/{mod.rs,session.rs}`,
`src/ipc/commands.ts`, `src/App.tsx`, `src/copy.ts`, `src/config.test.ts`.

**Interfaces — produces:**
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum CloseAction { Hide, Quit, AskStopAndQuit }
pub fn route_close(phase: Phase, tray_host: bool) -> CloseAction; // idle → Quit; recording|paused|summarizing → Hide if tray_host else AskStopAndQuit
pub trait WindowControl: Send + Sync { fn hide(&self) -> Result<(), String>; fn show_and_focus(&self) -> Result<(), String>; fn exit(&self, code: i32); }
pub async fn on_close_requested(core: &Arc<AppCore>, win: Arc<dyn WindowControl>); // caller already called prevent_close()
pub async fn quit(core: &Arc<AppCore>, win: &dyn WindowControl);                    // session.shutdown() then exit(0); a shutdown error is logged, exit still 0
pub fn tray_state(view: &SessionView, now_ms: Millis) -> TrayState;
pub async fn run_tray(core: Arc<AppCore>, actions: BoxStream<'static, TrayAction>, win: Arc<dyn WindowControl>);
// commands/session.rs
pub async fn quit_app(core: &Arc<AppCore>, win: &dyn WindowControl) -> Result<(), CommandError>;
```
Behaviour: `tray_host = !cached_status().degraded`. `on_close_requested` reads `cached_phase()`; Hide hides the
window and emits `WindowHidden(true)`; the first Hide ever (settings `close_toast_shown == false`) emits
`Toast("WorkLens keeps recording in the background")`, saves the flag and hides 1500 ms later (a second close
meanwhile hides at once) — decision: the toast must be visible before the window goes; AskStopAndQuit emits
`CloseRequested`; Quit runs `quit`. Any error in the handler (cache read, flag save) while the cached phase is
not idle → Hide; while idle → the window stays open and the error is logged. The status cache is updated
synchronously by every session command before it returns. `RunEvent::ExitRequested` → `prevent_exit()` unless
`quit` is running. Tray: idle → `Idle`; recording → `Recording{label: "WorkLens · Recording {format(now -
started_at)}"}` (core `format::format`, e.g. "2h 14m"); summarizing → `Recording{label: "WorkLens ·
Summarising"}`; paused → `Paused{label: "WorkLens · Paused"}` or "WorkLens · Paused until {HH:MM}"; recording or
paused with any `capture_paused` reason → `Degraded`. `run_poll` calls `platform.set_tray` when the state
changes (the label changes at most once a minute). Tray actions: PauseResume → pause (recording) or resume +
resync (paused), ignored otherwise; StopSummarize → `stop_and_summarize`; Open → `show_and_focus` +
`WindowHidden(false)`; Quit → `quit`.
Header (56 px, `data-tauri-drag-region` on the header and on every non-interactive direct child; text inside
uses `pointer-events: none`; buttons never carry it): left — `StatusPill` (StatusDot + "Recording · {h}h {m}m" /
"Paused" / "Paused until {HH:MM}" / "Idle" / "Summarising" / "Connecting extension…" while `linking` /
"Degraded") with a slot under it for S6b's evidence line (`Header({ evidenceSlot?: ReactNode })`); centre —
date "Fri 24 Oct" (`en-GB`, weekday short, day numeric, month short); right — `CostPill` ("${usd 2dp} · {n}
tokens", n ≥ 1000 shown as "{n/1000 rounded}k", refreshed on `summary` and every 60 s), gear (`openSettings()`),
minimise (`getCurrentWindow().minimize()`) and close (`getCurrentWindow().close()`) circular glyphs, no maximise
glyph. Double-click maximise is Tauri's drag-region behaviour (verified manually; if it does not toggle on this
WebKitGTK, add `onDoubleClick → toggleMaximize()` and record it). `WindowEdges` renders 8 zones of 6 px calling
`getCurrentWindow().startResizeDragging(direction)`; re-verify the method and direction names in
`node_modules/@tauri-apps/api/window.d.ts` (P2) and record them in the report. The frontend answers
`close-requested` with `useModal().confirm({title: "Stop session and quit?", body: "Recording stops now.
Frames not yet summarised stay encrypted until you open WorkLens again.", confirmLabel: "Stop and quit",
cancelLabel: "Keep recording"})` and on confirm calls `quitApp`.
`docs/probes/desktop-manual.md` (format of `docs/probes/*.md`: a `field=pending` header, then sections) lists
for the user: drag, edge resize, double-click maximise and Super+drag on Wayland and on Xwayland
(`GDK_BACKEND=x11`); close glyph / Alt+F4 / Ctrl+W while recording, summarizing and idle; the no-extension modal;
the tray menu's five items and four icon states against the real extension (S3 only ran them on the fake);
WorkLens's own window reported hidden with reason `self` (`worklens probe gnome --print-events`) — if its
wm_class is not `com.nadelacruz.worklens`, record the real value; one screenshot at 1440, 1150 and 1024 px
wide for the S6a PR; `prefers-reduced-motion` honoured by WebKitGTK (P5; GNOME "Reduce animation"); idle CPU
of a hidden recording window < 1 % in `top` for 5 minutes; Orca reads status-bar changes; the pre-webview
dialogs (`chmod 000` a copy of the DB dir for "couldn't start"; a DB with `PRAGMA user_version = 99` for "Update
WorkLens…"; a second launch for "already running"); `tauri_dev=` line of `gnome-capture.md`; run
`docs/probes/browser-latency.md` (handoff item 9); Ctrl+Shift+C opens the inspector only in debug builds.

**Tests:** Rust: `route_close_table` (4 phases × tray host yes/no); `close_while_recording_hides_and_quit_never_runs`;
`close_while_summarizing_hides`; `close_when_idle_quits_after_shutdown`; `close_while_degraded_and_recording_asks`
(`CloseRequested` emitted, window untouched); `close_right_after_start_hides` (Review Focus 4: `start_session`
then immediately `on_close_requested` → Hide); `first_hide_shows_the_toast_once_then_hides` (FakeTimer 1500 ms;
second time no toast); `close_handler_error_while_recording_hides` (settings table dropped so the flag save fails
→ still hidden); `tray_state_labels_and_degraded`; `tray_actions_dispatch` (pause, resume + resync, stop, open
emits `WindowHidden(false)`, quit exits 0 after shutdown). vitest: `every direct header child carries the drag
attribute or is interactive with pointer-events none on text` (static DOM walk); `close glyph calls close() and
never hide()`; `minimise calls minimize()`; `status pill copy per phase and linking`; `cost pill formats $0.42 ·
128k tokens`; `close-requested opens the modal and confirm calls quit_app`; `edges call startResizeDragging
with the zone's direction`; `config.test.ts` adds `decorations: false`.

- [ ] Write the tests; see them fail.
- [ ] Implement; write `docs/probes/desktop-manual.md`; run the checks.
- [ ] Commit `feat(desktop): titlebar chrome, one close router and the GNOME tray`.

## Carry-forward obligations — where they land

- S3 "never drop session/liveness events" and "pending buffer unbounded; stale-owner test" → Task 1.
- S3 Task 2 own-app wm_class and S3 Task 5 panel/SetStatus on the real extension → Task 9 manual checklist.
- S4 Task 1 F1 parse/lossy paths → Task 3 (handled in the client; documented, tested by the mapping tests).
- S4 Task 6 re-announce on unlock/active (+ wake) and resync on resume → Task 4 (app-side replay; no extension
  change). Picker `hide_app` scope and "forward-only" copy → S6b.
- S4 final fix wave: `NoFocus → NotFocused` (Task 3), `retry_spilled(Failed)` after open and on network return
  (Tasks 4-5, periodic), notices pull-only (Task 4 poll), Stop on its own task (Task 4), local DayRange (Task 4
  `Zone`), picker copy (S6b).
- S2 Task 8 `ensure_frame_key` race → Task 3. S2 Task 14 "never render Markdown output as HTML" → Global
  Constraints + Task 6 source rule.
- S5 handoff 1-5, 8 (log `buffered`) → Task 4; 9 → Task 9 checklist; 6-7 and "warn before Approve when
  superseded" → S6b (data: `ProfileView.supersedes`, Task 4).
- Ruled out here (with reason): audit lines for approve/revoke/rename and redaction of `extension.js`
  `console.warn` → S7 (the S7 plan owns `audit()` and log hygiene); `Secret<T>` zeroize → final stack review
  (parked); Snap/Flatpak manifests, Firefox signing, Chrome Web Store `key`, bundling the CLI sidecar → S8 / Open
  Question 3; e2e WebKitWebDriver smokes → no GUI for agents, replaced by vitest + `desktop-manual.md`;
  `themes.json` with Espresso Ember → V2.1 (the dark palette is undesigned, TODOS.md; D1 chose one stylesheet).
