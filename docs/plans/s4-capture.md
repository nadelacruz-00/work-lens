# Wave S4 — Events, the browser gate, capture policy, frame lifecycle and the session

Spec (binding authority): `/home/nadelacruz/.gstack/projects/work-lens-linux/nadelacruz-unknown-design-20261022-151646.md`.
Spec tasks covered: T8, T9, T22, the core half of T34 (eng review 2 D10), plus `worklens day`. Key spec ranges: event
model, privacy, AFK, frame lifecycle, capture policy, browser gate (193-283); F1-F4 (1207-1239); state machines
(1250-1275); Section 2 rows (1360-1403); Section 4 shadow paths and 4a-4d (search "### Data flow tracing" and
"### Async ordering"); Section 6 rows for core::capture and core::events; eng review 2 D10 (search "R21").

## Global Constraints

- Repository root `/home/nadelacruz/Development/work-lens-linux`, branch `v2/s4-capture` (stacked on `v2/s3-gnome`).
  Never push, never create remotes, never touch other branches.
- Checks per task: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (build the frontend first: `npm run build` in apps/desktop; WebKitGTK headers are installed on this machine) (prefix
  `export PATH=$HOME/.cargo/bin:$PATH`).
- All of this wave lives in `crates/core` (no OS calls; denies unwrap/expect) except the `worklens day` CLI. The
  platform is reached only through values handed in by the caller (FocusEvent-like structs defined in core; core never
  imports `worklens-platform`). The desktop app (wave S6) adapts `worklens_platform::FocusEvent` into core's types.
- Concurrency rules from spec 4b-4d are requirements, not suggestions: timers owned by the open event, one
  `Mutex<SessionState>` for event/frame state transitions, `JoinSet` for in-flight uploads with a 60 s ceiling on Stop.
  Use tokio (core's optional `tokio` feature from wave S2; this wave may extend it with `sync`, `rt`, `macros`) and the
  S2 `Clock`. Every ordering test uses `FakeClock` and controlled delivery; no real sleeps longer than 50 ms in tests.
- Exact values: settle 1.5 s; periodic 60 s (configurable 30-300 s); caps 30 frames/event and 400/session; batch 6
  frames or 10 min from its first frame; memory cap 300 frames or 96 MB (reaching it is a failure → spill); retries per
  S2 RetryPolicy; spill purge after 24 h; browser gate window: event ts ≥ FocusChanged ts − 100 ms, wait ≤ 500 ms;
  stale browser events older than 10 min are stored but never used by the gate; titles truncated to 1 KB (UTF-8
  boundary safe) and URLs to 2 KB with query string and fragment stripped; idle threshold default 5 min.
- Privacy invariants (tests must assert them): hidden rows carry NULL title and URL (also a DB CHECK from S2);
  `SELECT count(*) FROM events WHERE hidden = 1 AND (title IS NOT NULL OR url IS NOT NULL)` is 0 after every gate test;
  spilled frame bytes begin with the AES-GCM envelope header and never equal the plaintext; with the keystore
  unavailable no frame row with bytes is written; capture is never called for a personal/hidden/own-app window.
- TDD for every behaviour. Commits: conventional prefix, body ends with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`; stage files explicitly.

### Task 1: Event ingest (shell focus, manual tasks) with shadow-path handling

Spec: F1 (1207-1213), F1 shadow paths (Section 4), privacy at the event layer (215-230), own app id (366-369).
`core::events`: `ShellFocus { wm_class: Option<String>, title: Option<String>, window_id: Option<u64>, hidden: bool,
ts_ms }` (core's own type), `EventLog::new(store, clock)` with `on_shell_focus(&ShellFocus) -> FocusOutcome` that
closes the previous open shell event at `ts_ms` and opens a new one; same `window_id` and title as the open event →
extends it (no new row); empty/missing wm_class → `app_id = "unknown"`; titles truncated to 1 KB on a char boundary;
hidden focus → row with `hidden = 1`, `hidden_reason` given by the caller, NULL title/url; wm_class
`com.nadelacruz.worklens` → hidden with reason `self` regardless of input; `add_manual_task(title, minutes, day, at)`
validating 1..=1440 minutes and a non-empty title (`EventError::Validation(&'static str)` with the design's copy
"Give the task a name" / "1 to 1,440 minutes"); `close_open(at_ms)`. Tests for every shadow path in F1 plus the privacy
invariant query.

### Task 2: AFK, lock and sleep handling and `worklens day`

Spec: AFK/lock/suspend (232-239), Section 6 row "core::events afk/lock" (Locked closes, Unlocked reopens;
PrepareForSleep without Locked; idle threshold boundary 5:00 vs 4:59), assertion 5 (no open interval overlaps
[Locked, Unlocked]). `EventLog::on_session(SessionSignal { Locked, Unlocked, Idle, Active, Sleep, Wake }, ts_ms)`:
Locked/Idle/Sleep close the open event at `ts_ms` and insert an `afk = 1` gap event that stays open until
Unlocked/Active/Wake (which close the gap and reopen nothing until the next focus) — the next `on_shell_focus` reopens
work time; repeated Locked is idempotent; Sleep without Locked behaves like Locked. Idle detection itself happens in
the extension (threshold there); core only receives signals. CLI `worklens day --db <path> [--date YYYY-MM-DD]
[--tz-offset-minutes N]` prints the day's events as `HH:MM–HH:MM  <app or "Hidden"/"Away">  <title or "">` with afk gaps
as "Away" and hidden rows as "Hidden"; integration test over a temp DB built through `EventLog`.

### Task 3: Browser events and the fresh-event gate (D9)

Spec: F2 (1215-1222) and its shadow paths, browser gate rule (265-283), 4a, Section 6 gate row, security T2 (296-297:
a browser event can only authorise a window whose shell app_id is a known browser and whose title matches),
eng review 2 D9 hidden reasons (`no_work_signal` vs `helper_offline`, search "R18").
`core::events::browser`: `BrowserEvent { profile, token_ok: bool, kind: Focus | Blur, url: Option<String>, title:
Option<String>, ts_ms }`; `EventLog::on_browser(&BrowserEvent)` stores approved focus events (`source = 'browser'`,
URL cleaned per Global Constraints; duplicates by (profile, title, url, ts) are idempotent; events older than 10 min
relative to the clock are stored but flagged unusable for the gate); unapproved tokens are never stored (returned as
`BrowserOutcome::PairingRequest { profile }` for the UI's "asking to pair" list).
`core::events::gate::Gate`: `decide(shell: &ShellFocus, helper_connected: bool) -> GateDecision { Allow, Deny {
reason }, Wait { until_ms } }` + `on_browser_event` resolving waits: Allow only for a browser wm_class (S2
`rules::browser_title::is_browser`) when a Focus event from an approved profile with `ts ≥ shell.ts − 100` and a
sanitised-title match (S2 `sanitize_title_pattern`) arrives by `shell.ts + 500`; a Blur from that profile after
Allow stops periodic capture for that window (`GateDecision` exposes `periodic_allowed`); non-browser apps → Allow
unless hidden. Deny reasons map to `hidden_reason`: helper not connected → `helper_offline`, else `no_work_signal`.
Tests (fake clock, both delivery orders from 4a): personal window focused right after a work window with blur at +120 ms
and at +5 ms → zero Allow; work focus event at +80 ms → Allow; skew −100 ms boundary (−100 allowed, −101 denied);
title collision (work "New Tab" → personal "New Tab") denied; helper absent → `helper_offline`; stale (11 min) event
ignored; forged event naming a non-browser window cannot Allow it; privacy invariant query after each test.
Also extend S2's `rules::browser_title::sanitize_title_pattern` with the Linux window-title suffixes so a shell title
like `Gmail — Mozilla Firefox` matches the extension's tab title `Gmail`: ` — Mozilla Firefox`, ` - Mozilla Firefox`,
` — Zen Browser`, ` — Zen`, ` - Chromium`, ` - Brave`, ` - Google Chrome` (em dash and hyphen forms; verify current
Firefox/Zen title formats from their source or documentation and cite it in the report), with one test per suffix.

### Task 4: Capture policy with settle, cadence, caps, dedup and the pause state

Spec: capture policy (258-263), T22 settle (1.5 s cancelled by further focus), caps, dHash dedup (S2 Task 3 sensitivity
semantics), 4b, Section 2 CapReached (1389), eng review 2 D10 (`CapturePaused(reason)` with `keystore_locked |
spending_cap | key_missing | key_rejected`; no frame taken or spilled while paused; auto-resume).
`core::capture::policy::CapturePolicy` driven by the session: `on_focus(event_id, decision)` schedules a capture 1.5 s
later (cancelled by another focus), then every 60 s while that event stays open and the gate's `periodic_allowed`
holds; `on_event_closed` aborts the timer under the session mutex; a tick re-checks the open event after acquiring the
lock (4b); per-event 30 and per-session 400 caps return `CaptureError::CapReached` once and stop further captures
(logged at info); dedup drops a frame whose dHash matches the previous frame of the same event under the V1 threshold;
`pause(reason)`/`resume(reason)` with the four reasons (resume only clears its own reason; capture runs when no reason
is set). The actual capture is a caller-supplied async closure/trait (`Capturer`) so tests use a fake.
Tests: three focus changes within 1 s → one capture; 60 s cadence with fake clock; caps at 30/400; 4b both orders (close
before tick, tick before close) → zero captures after close; paused with `key_missing` → no capture calls; resume with
a different reason keeps it paused; dedup with equal hashes.

### Task 5: Frame lifecycle — batching, spill encryption, retry, purge

Spec: frame lifecycle (241-256), FRAME and BATCH state machines (1259-1268), 4c, 4d, Section 2 rows MemoryCap,
StoreError::Crypto/Io, Timeout/Server/RateLimited → spill, Refusal/Empty → failed_permanent, Section 6 row "frame
lifecycle", assertion 4. Dependency: `aes-gcm` (AES-256-GCM).
`core::capture::frames::FrameStore` (memory-first): frames held in memory per open batch; a batch is sent at 6 frames
or 10 min after its first frame; sending calls S2's `summarise_batch` (via a caller-provided async sender so tests use
the fake client); success → frames `uploaded` and bytes dropped, tasks merged with S2 `merge_incremental` and inserted
into `tasks`; `BatchFailure::Failed`/`Stopped` → spill the batch's frames encrypted (envelope `WLF1` magic + 12-byte
nonce + ciphertext, key from `ensure_frame_key`; keystore unavailable → drop bytes, record the loss, never write
plaintext); `Permanent` → batch `failed_permanent`, frames spilled and kept 24 h; memory cap (300 frames or 96 MB) →
spill oldest unsent frames; retry spilled frames on demand (`retry_spilled()`), purge spilled bytes older than 24 h or
on `discard_spilled()`; `spill_all_on_exit()`; `lost_frames_on_launch()` returns the HH:MM range of in-memory frames lost
in a crash (from a `pending_since` setting written when the first unsent frame arrives and cleared on send/spill).
Stop support: `close_queue()` then `await_in_flight(ceiling = 60 s)` over a `JoinSet`, stragglers marked failed and
spilled (4c). Spill vs upload (4d): one mutex; `spill()` skips `uploaded`; deletion idempotent.
Tests: 6 frames → one batch sent and bytes dropped; 10-min timer sends a 2-frame batch; 3 failures → spilled and
envelope check; memory cap with cap = 3 in test config → oldest spilled; keystore unavailable → zero byte rows; 24 h
purge; discard; exit spill; crash range; 4c (fake sender resolving after Stop) and 4d both orders.

### Task 6: Session state machine and Stop & Summarize

Spec: SESSION state machine (1253-1257: invalid commands rejected and logged), F4 (1233-1239), LLM pipeline 344-345
(Stop retries spills, waits for in-flight batches, then runs pass 2), Section 2 pass-2 failure (draft stays previous).
`core::session::Session` owning `EventLog`, `Gate`, `CapturePolicy`, `FrameStore` behind one `Mutex<SessionState>`:
commands `start`, `pause { until_ms: Option }`, `resume`, `stop_and_summarize(pass2 deps)`; states `idle | recording |
paused | summarizing`; invalid transitions return `SessionError::InvalidTransition { from, command }` and are logged;
timed pause auto-resumes at `until_ms` (fake clock test); auto-pause reasons from lock/idle/sleep are recorded without
changing the user-visible state (spec 1255). `stop_and_summarize`: close the batch queue, await in-flight (60 s),
retry spills once, build the S2 `Pass2Input` for the day, run S2 `run_pass2`; `Ok(None)` (zero events) → no draft and
`SummaryOutcome::NothingRecorded`; success → insert draft (S2 drafts) and return it; failure → previous draft kept,
`SummaryOutcome::Failed(err)`. The session row in `sessions` tracks state and timestamps.
Tests: every valid transition; Pause from idle / Stop from idle / Start while summarizing rejected; timed pause resumes;
stop with an in-flight batch waits for it (4c); zero-event day → NothingRecorded and no LLM call; pass-2 failure keeps
the previous draft.
