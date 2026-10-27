# Wave S6b — Desktop views: Live Workspace, Report Studio, Privacy, Settings, Costs, Calendar

> **For agentic workers:** REQUIRED SUB-SKILL: use superpowers:subagent-driven-development (or
> superpowers:executing-plans) to implement this plan task by task. Each task's steps are checkboxes.

Spec (binding authority): `/home/nadelacruz/.gstack/projects/work-lens-linux/nadelacruz-unknown-design-20261022-151646.md`.
Spec tasks covered: T11b, T12, T14, T15, T29, T30 (app part; `unfinalize(day)` and `key_info()` already landed
in S2 with their tests — see `crates/core/src/eod/drafts.rs` and `crates/core/src/llm/client.rs`), the T34 UI
part (Start soft line), T33's Costs anchor number. Key ranges: event model and privacy (193-236; Merge Day 217),
LLM pipeline (332-350: finalize, Unmark, Yesterday's Ref, "never include"), browser pairing (392-423),
information architecture (441-465), state matrix (498-541, every screen), first-run checklist (543-564), design
system reference (566-637), project mapping (325-330), security T10 pattern limits (294-310), Section 2 rows
(1349-1414: ClipboardError, ModelUnavailable, Refusal/Empty, HostError), F4 (1233-1239), Section 4 interaction
table (1536-1554), Section 11 state coverage and flow (1767-1802), CEO R-COSTS/R-CALENDAR (search
"## currentDecision (R-COSTS)"), design review Pass 4 D11 and Pass 7, eng review 2 D2/R2, D7/R15, D9/R18, D10/R21,
R11/R22 (search "### R1"), S5 hand-off `.superpowers/archive/s5-browser-S6-handoff.md` items 6-7 and its
Follow-up.

**Goal:** every V2.0 screen on top of the S6a shell: Live Workspace (recording and reviewing modes, feed,
evidence line, session card, offline tasks), Report Studio (draft, edits, Regenerate, Yesterday's Ref, Merge
Day, Copy for Email, Export Markdown, finalize and Unmark), Privacy & Browser Rules, the Settings sections, the
first-run checklist, API Credits & Costs and Workload & Calendar, with every state-matrix cell reachable.

**Architecture:** read models are small pure functions in `crates/core/src/reports/` over the store; the desktop
crate adds command handlers (plain functions over `AppCore`, S6a pattern) and React views that use only S6a's
bridge, hooks and primitives. The GNOME extension gains one settings pair on its D-Bus interface (hidden apps,
idle threshold) behind two default `Platform` methods.

**Tech stack:** as S6a, plus `tauri-plugin-clipboard-manager` 2.5.0 (Rust) and `@tauri-apps/plugin-dialog`
^2.8.3 (npm).

**Depends on S6a** (`v2/s6a-shell`). S6b imports, unchanged: Rust `AppCore` (+ `CoreParts`, `refresh_status`,
`cached_status`, `emit_pairing`, `save_settings`, `pass2_deps`), `CommandError`, `UiSink`/`UiEvent`,
`SessionView`, `PairingState`/`ProfileView`, `SummaryEvent`, `NoticeCenter::{set, clear, is_active}`,
`Condition`, `NoticePayload`, `SettingsHandle`, `LlmHandle`, `SettingsSender::use_fallback_once`, `Zone`,
`commands::handler()`, `commands::session::*`, `notices` commands (`notice_action`, `discard_spilled`,
`open_link`/`LinkId`), `llm::client_from_keystore`, the `testing.rs` harness (`TestCore`, `FakePlatform`,
`RecordingSink`); core `settings::{AppSettings, load, save, get_text, set_text, delete}`,
`reports::cost::{CostTotal, total}`, `PauseReason::DiskFull`. TypeScript `ipc/bridge.ts` (`call`, `subscribe`),
`ipc/types.ts`, `ipc/commands.ts`, `state/session.ts` (`useSessionView`), `state/pairing.ts`
(`usePairingState`), `layout/nav.ts` (`useNav`, `ViewId`, `SettingsAnchor`, `LayoutMode`),
`layout/shortcuts.ts` (`useShortcut("copyForEmail", …)`), `notices/NoticeHost.tsx` (`useToast`, `useModal`),
`components/primitives/*` (PillButton, Segmented, CircularCheckbox, Chip, SurfaceCard, TextField, StatusDot),
`components/Header.tsx` (`evidenceSlot`), `settings/registry.tsx` (`settingsSections`), `copy.ts`,
`test/bridge-mock.ts` (`installBridgeMock`), `styles/theme.css` utilities (`wl-focus`, `wl-reveal`, `wl-fade`).

## Global Constraints

- Repository root `/home/nadelacruz/Development/work-lens-linux`, branch `v2/s6b-views`, stacked on
  `v2/s6a-shell`. Never push, never create remotes, never touch other branches. Do not commit this plan file.
- Toolchain, check order, frontend versions, layering, privacy invariants, copy rules, design tokens, motion,
  layout and keyboard values, testing reality, TDD and the commit trailer: exactly as S6a's Global Constraints
  (`docs/plans/s6a-shell.md`), restated where they bite:
  - `export PATH=$HOME/.cargo/bin:$PATH`; npm = `COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2` in
    `apps/desktop`; per task: `cargo fmt --all -- --check`, `npm run build`, `cargo clippy --workspace
    --all-targets -- -D warnings`, `cargo test --workspace`, `npm test`, `npm run build`; `gjs -m
    extensions/gnome-shell/tests/run.js` when the extension changes (Task 5).
  - New dependencies allowed in this wave, nothing else: `tauri-plugin-clipboard-manager = "2.5.0"` (Rust only)
    and npm `@tauri-apps/plugin-dialog ^2.8.3` (the Export Markdown save dialog; S6a already has the Rust plugin),
    both in Task 4. No chart, virtual-list or date library: charts and
    the capacity ring are plain SVG; the feed renders at most 200 rows (decision below).
  - Privacy: no DTO carries a hidden row's title, any event URL, a token or token hash, or the API key; hidden
    feed rows render no title even if one were present; model and event text render as React text nodes only
    (the Copy for Email HTML goes to the clipboard, never into the DOM).
  - Commits: conventional prefix, explicit staging, body ends with
    `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` then
    `Claude-Session: https://claude.ai/code/session_01Nu4ELuWkYqVjFCgwRT2u9g`.
- Fixtures and examples use "Client A", "Project B", "Example Corp"; never names from the spec, Stitch mocks or
  V1 exports.
- Times shown to the user are local 24-hour `HH:MM` (`en-GB`); durations use the `2h 34m` form of core
  `format::format` (TS port `formatDuration(ms)` in `src/format.ts`, tested against the same vectors).
- Defaults fixed by this plan (decisions): spending cap $15.00 (state matrix), weekly capacity 40 h, overwork
  day 10 h (600 min), feed page 200 rows, Calendar default grid Week (Pass 1 left it to T14), Costs chart default
  Month.

## Review Focus

1. Window titles and profile names that are 1 KB long, contain `<script>`, emoji, RTL text or a newline: rows,
   chips, pairing rows and the evidence line must render them as inert text, ellipsised on one line, without
   breaking the grid — Task 1 `long hostile titles render as inert single-line text` and Task 6 `pairing rows
   ellipsise long names`.
2. A recording that runs across local midnight, or Stop pressed at 00:05: the draft, feed and Calendar use the
   local day of the moment they are asked about; nothing is attributed twice or lost — Task 3
   `stop_after_midnight_summarises_the_new_day_only` and Task 10 `a_row_across_midnight_splits_between_days`.
3. Regenerate clicked twice quickly, or Regenerate while a Stop is still summarising: one new draft row, the
   first run cancelled, Copy disabled meanwhile — Task 4 `second_regenerate_cancels_the_first_and_leaves_one_row`
   and `regenerate_is_refused_while_summarizing`.
4. Wayland session without a clipboard manager (Copy fails): the text is offered in a selectable panel, the draft
   is not marked final, and Mark as sent still works — Task 4 `clipboard_failure_offers_the_text_and_does_not_finalize`.
5. "Test key" while offline or OpenRouter returns 5xx: "Couldn't reach OpenRouter" with Retry, never "Key
   rejected", and capture stays paused — Task 7 `test_key_network_error_is_unreachable_not_rejected`.

---

### Task 1: Activity feed, evidence line and hidden-reason chips

Spec: state matrix "evidence" and "feed rows" rows (D9, D5), R12/R18 (`hidden_reason` values, chip copy and the
Privacy link sentence), eng review 2 code-quality "hidden_reason fixture parity" (`fixtures/ipc/hidden_reasons.json`
asserted by a cargo test and a vitest test), state matrix "error: batch failed_permanent: inline notice in the
feed group" and Section 2 Refusal/Empty and ModelUnavailable rows, Section 4 "Lists: 400+ feed rows", Section 6
desktop row ("400-row feed").

**Files:** create `crates/core/src/reports/{feed.rs,evidence.rs}` (+ `reports/mod.rs` exports),
`fixtures/ipc/hidden_reasons.json`, `apps/desktop/src-tauri/src/commands/feed.rs`,
`apps/desktop/src/live/{Feed.tsx,FeedRow.tsx,TimelineStrip.tsx,EvidenceLine.tsx,FailedBatchNotice.tsx}` (+ tests),
`apps/desktop/src/format.ts` (+ test), `apps/desktop/src/hidden-reasons.test.ts`; modify
`crates/core/src/events.rs` (`HiddenReason::parse`, `HiddenReason::ALL`), `commands/mod.rs`, `ipc/{types,commands}.ts`,
`copy.ts`, `App.tsx` (pass `<EvidenceLine/>` as the header's `evidenceSlot`).

**Interfaces — produces:**
```rust
// core::events
impl HiddenReason { pub const ALL: [HiddenReason; 5]; pub fn parse(s: &str) -> Option<HiddenReason> }
// core::reports::feed
pub const FEED_PAGE: usize = 200;
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum FeedKind { Captured, Visible, Hidden, Away, Manual }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct FeedRow { pub kind: FeedKind, pub event_id: i64, pub started_at_ms: Millis,
    pub ended_at_ms: Option<Millis>, pub app_id: Option<String>, pub title: Option<String>, pub hidden_reason: Option<HiddenReason>, pub count: u32 }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct FeedPage { pub rows: Vec<FeedRow>, pub has_earlier: bool }
pub fn feed(store: &Store, day: &DayRange, before_ms: Option<Millis>, limit: usize) -> Result<FeedPage, StoreError>;
pub fn app_label(app_id: &str) -> String;
#[derive(Debug, Clone, PartialEq, Eq)] pub struct FailedBatch { pub batch_id: i64, pub ordinal: u32, pub frames: usize }
pub fn failed_permanent_batches(store: &Store, day: &DayRange) -> Result<Vec<FailedBatch>, StoreError>;
// core::reports::evidence
#[derive(Debug, Clone, PartialEq, Eq)] pub enum Evidence { Nothing, Waiting,
    Captured { at_ms: Millis, app_id: Option<String>, profile: Option<String> }, Hidden { reason: HiddenReason }, Away { since_ms: Millis } }
pub fn evidence(store: &Store, now_ms: Millis) -> Result<Evidence, StoreError>;
// desktop commands/feed.rs
pub async fn get_feed(core: &AppCore, before_ms: Option<i64>, before_id: Option<i64>) -> Result<FeedPageView, CommandError>; // (started_at, id) cursor
pub async fn get_evidence(core: &AppCore) -> Result<EvidenceView, CommandError>;
pub async fn get_failed_batches(core: &AppCore) -> Result<Vec<FailedBatchView>, CommandError>;
pub async fn retry_batch(core: &AppCore, batch_id: i64) -> Result<usize, CommandError>;
pub async fn retry_batch_with_fallback(core: &AppCore, batch_id: i64) -> Result<usize, CommandError>; // armed only when the retry dispatches
pub async fn discard_batch(core: &AppCore, batch_id: i64) -> Result<usize, CommandError>; // that batch's spilled frames only
```
```ts
export type HiddenReasonId = "no_work_signal" | "not_approved" | "hidden_app" | "helper_offline" | "self";
export const HIDDEN_REASONS: HiddenReasonId[];
export interface FeedRowView { kind: "captured" | "visible" | "hidden" | "away" | "manual"; eventId: number; startedAtMs: number;
  endedAtMs: number | null; app: string | null /* app_label */; title: string | null; reason: HiddenReasonId | null; count: number }
export interface FeedPageView { rows: FeedRowView[]; hasEarlier: boolean }
export type EvidenceView = { kind: "nothing" } | { kind: "waiting" } | { kind: "captured"; atMs: number; app: string | null; profile: string | null }
  | { kind: "hidden"; reason: HiddenReasonId } | { kind: "away"; sinceMs: number } | { kind: "paused"; reason: CapturePauseReason };
export interface FailedBatchView { batchId: number; ordinal: number; frames: number }
export function formatDuration(ms: number): string; export function hhmm(ms: number): string;
```
Rules: `feed` returns shell, manual and AFK rows overlapping the day (browser-source rows excluded, as
`render_day`), newest first, `limit` rows starting before `before_ms`; consecutive (in that order) hidden rows
with the same `app_id` and reason fold into one row (`count` = rows folded, `started_at_ms` the earliest,
`ended_at_ms` the latest); `Captured` = a visible shell row with a frame in state `captured`, `uploaded` or
`spilled`; hidden and away rows always carry `title: None`. `app_label`: a browser family's display name
(`rules::browser_title::browser_family`), else the segment after the last `.` with its first letter
upper-cased (`org.gnome.Nautilus` → "Nautilus", `firefox` → "Firefox", `zen` → "Zen"). `evidence`: the newest
shell or AFK row started at or before now: AFK → `Away{since}`; hidden → `Hidden{reason}` (`hidden_app` when
NULL); visible with frames → `Captured{at = newest frame, app, profile = profile of the browser row open at
that frame}`; visible without frames → `Waiting`; no row → `Nothing`. The desktop answers `paused` (first
`capture_paused` reason) instead whenever capture is paused. `ordinal` = position of the batch among its
session's batches by `opened_at`, 1-based; `frames` = its frames in state `spilled`.
UI copy (exact, in `copy.ts`): evidence "Last capture {HH:MM} · {app}" + " · {profile} profile" when known;
"Hidden · no work-profile signal" / "Hidden · not approved" / "Hidden · helper offline" / "Hidden · hidden app"
/ "Hidden · WorkLens"; "Waiting for the first capture"; "Away since {HH:MM}"; paused "Capture paused · keystore
locked" / "· no API key" / "· API key rejected" / "· spending cap reached" / "· disk full"; nothing renders no
line; the line shows only while recording or paused (mono 13 px, `#231f20`, `aria-live=polite`). Chips:
"Captured" (sage); "No work-profile signal", "Not approved", "Helper offline" (link to Privacy anchor
`privacy-profiles`), "Hidden app", "WorkLens" (link to `privacy-hidden-apps`); the no-work-signal chip carries
the description "Personal and unnamed profiles never send anything; a work profile needs the helper connected".
Rows: captured/visible = app glyph (circle with the label's first letter) · `HH:MM` (mono) · title · chip;
hidden = app label (or "Hidden app") · duration · reason chip; folded = "{app} · {count} windows · {duration}"
with `aria-label` "{count} hidden windows, {app}"; away = "Away · {duration}"; manual = "Offline task ·
{title} · {duration}". The feed is `role=list`, refreshed every 5 s while recording and on `summary`; it shows
one page of ≤ 200 rows with "Show earlier" (next older page replaces it) and "Show newer" — decision: the
200-row page bound is the virtualisation (no list library). `TimelineStrip` (reviewing mode): one bar of the
page's rows sized by duration (captured sage, visible hairline, hidden muted, away striped hairline), a
`button` with `aria-expanded` that expands the full feed. `FailedBatchNotice` above the feed group: "Batch
{ordinal} couldn't be summarised" [Retry] (`retry_batch`) [Use fallback model] (only when
`fallbackModels` is non-empty; `retry_batch_with_fallback`) [Discard] (`useModal().confirm({title: "Discard {n}
waiting frames?", body: "They can't be summarised or recovered after this.", confirmLabel: "Discard",
cancelLabel: "Keep", tone: "coral"})` → `discard_batch`; every action is scoped to that batch).

**Tests:** core `feed_is_newest_first_and_paged` (250 rows → 200 + `has_earlier`; `before` → the other 50);
`consecutive_hidden_rows_of_one_app_fold` (3 same app+reason → one row, count 3; a visible row between breaks
the fold; another reason does not fold); `hidden_and_away_rows_carry_no_title_and_browser_rows_are_absent`;
`captured_means_a_kept_frame` (purged-only frame → `Visible`); `evidence_cases` (captured with a work profile,
each hidden reason, waiting, away, nothing); `app_labels`; `failed_permanent_batches_number_by_session_order`;
`hidden_reasons_fixture_matches_the_enum` (reads `fixtures/ipc/hidden_reasons.json`, equals `ALL` as_str in
order). desktop `paused_capture_overrides_evidence`; `feed_dto_has_no_url_field`. vitest: `400-row fixture
renders 200 rows and Show earlier`; `folded row is announced as N hidden windows, app`; `reason chips navigate
to their Privacy anchor`; `a hidden row never renders a title even if the DTO had one`; `one evidence string per
kind` (captured, hidden ×5, waiting, away, paused); `evidence line is aria-live polite and hidden when idle`;
`long hostile titles render as inert single-line text` (Review Focus 1: a 1 KB title with `<script>`, emoji and
RTL → no `script` element, `truncate` class); `failed batch notice offers fallback only when configured` and
`Discard asks first`; `formatDuration matches core vectors` (`0s`, `30s`, `5m`, `1h`, `2h 34m`);
`hidden-reasons.test.ts` (fixture equals `HIDDEN_REASONS`).

- [ ] Write the tests; see them fail (`cargo test -p worklens-core --features tokio`, `cargo test -p worklens-desktop`, `npm test`).
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): activity feed, evidence line and hidden-reason chips`.

### Task 2: Live Workspace layout, session card and offline tasks

Spec: information architecture Live Workspace (443-452: recording vs reviewing modes and their 1st/2nd/3rd),
state matrix Live Workspace first-run/empty/"manual task validation", Section 4 "Stop & Summarize double-click"
and "Add manual task" rows, user flow (Pause/timer, Degraded keeps manual tasks), layout D14 (stack below 1100),
SESSION state machine.

**Files:** replace `apps/desktop/src/views/LiveWorkspace.tsx`; create
`apps/desktop/src/live/{SessionCard.tsx,OfflineTaskCard.tsx,workspaceMode.ts}`,
`apps/desktop/src/studio/StudioRail.tsx` (+ tests), `apps/desktop/src-tauri/src/commands/day.rs`; modify
`commands/mod.rs`, `ipc/{types,commands}.ts`, `copy.ts`.

**Interfaces — produces:**
```rust
pub async fn add_manual_task(core: &AppCore, title: String, minutes: u32) -> Result<i64, CommandError>; // today, now; core copy as validation message
pub async fn get_day_overview(core: &AppCore) -> Result<DayOverview, CommandError>;
#[derive(Serialize)] #[serde(rename_all = "camelCase")]
pub struct DayOverview { pub today: String, pub has_draft: bool, pub yesterday: Option<YesterdayLine> }
#[derive(Serialize)] #[serde(rename_all = "camelCase")] pub struct YesterdayLine { pub finalized_at_ms: i64, pub projects: usize }
// yesterday = drafts::yesterday_ref(today); projects = distinct non-null project ids across its items
```
```ts
export type WorkspaceMode = "recording" | "reviewing";
export function workspaceMode(view: SessionView, hasDraft: boolean): WorkspaceMode; // reviewing iff phase idle && hasDraft
export function SessionCard(props: { setupSlot?: React.ReactNode; startNotes?: React.ReactNode }): JSX.Element;
export function OfflineTaskCard(props: { titleRef?: React.Ref<HTMLInputElement> }): JSX.Element;
export function StudioRail(props: { mode: WorkspaceMode }): JSX.Element; // Task 4 extends it
```
Layout: recording mode — grid `session column 320 px | feed 1fr (≥ 60 %) | studio rail 280 px`, the offline
task card under the session card; reviewing mode — `studio ~60 % | session card + export bar`, the timeline
strip under them; `stacked` layout mode (S6a `useNav().mode`) — one column in the IA's rank order. Session card
copy: idle "Not recording" [Start recording]; recording "Recording" + elapsed (mono, `formatDuration`, updated
each minute) [Stop & Summarize] [Pause ▾]; paused "Paused" / "Paused until {HH:MM}" [Resume] [Stop &
Summarize]; summarizing "Summarising" with both buttons disabled; Pause menu items "Pause", "Pause for 15
minutes", "Pause for 1 hour" (`pauseSession(null | now+900000 | now+3600000)`). A command in flight disables its
button until the command resolves and the next `session` event arrives (double-click → one call). Degraded:
Start disabled with "Recording needs the WorkLens GNOME extension." (the status bar names the fix); Stop stays
enabled for a running session; offline tasks stay enabled. Offline task: "Task" (maxLength 200) and "Minutes"
fields, [Add task]; inline coral-ink lines, no modal: empty → "Give the task a name", not an integer in 1..1440
→ "1 to 1,440 minutes" (a core `validation` error shows its message the same way); success → toast "Task added"
and cleared fields. Studio rail: recording mode "Draft appears when you stop"; idle without a draft — headline
"Nothing recorded yet today", body "Start a session and WorkLens drafts your end-of-day report here.",
[Start recording] [Add offline task] (focuses the task field), and mono "Yesterday: finalized {HH:MM} · {n}
projects" ("1 project") when `yesterday` exists.

**Tests:** vitest `workspaceMode table` (4 phases × draft yes/no); `recording layout at 1440 and stacked at 1024`
(mocked matchMedia, `data-layout`); `session card buttons per phase`; `double-click Stop calls stop once`;
`Pause for 15 minutes passes now + 900000` (fake timers); `degraded disables Start and keeps offline tasks`;
`offline validation messages inline for "", 0, 1441 and 2.5`; `added task toasts and clears`; `empty rail copy
and the yesterday line, singular and plural`; Rust `add_manual_task_uses_today_and_maps_validation` (empty title
→ code `validation`, message "Give the task a name"); `day_overview_counts_yesterdays_projects`.

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): Live Workspace modes, session card and offline tasks`.

### Task 3: Studio support in core (edits, Yesterday's Ref override, Merge Day, Regenerate, progress)

Spec: LLM pipeline (332-350: one finalized draft per day, latest wins; Yesterday's Ref editable before
regeneration), Section 4 "Regenerate twice quickly → second click cancels first; one draft row" and "Yesterday's
Ref edit then regenerate; edit after send → stored as override for that day; Reset to finalized", Unit of an EOD
and Merge Day (217-219), F4 shadow "regenerate while a draft exists → new draft row, old kept until finalize",
state matrix loading row ("Summarising · batch 3 of 7"), Section 6 render row ("empty section omitted").

**Files:** modify `crates/core/src/eod/{drafts.rs,pass2.rs,render.rs}`, `crates/core/src/session/{mod.rs,stop.rs}`
(+ a new `session/regenerate.rs`), `crates/core/src/capture/frames.rs`, `crates/core/src/reports/mod.rs` (+
`reports/sessions.rs`), the four `Pass2Deps { .. }` literals (core tests), and S6a's
`apps/desktop/src-tauri/src/core.rs` `pass2_deps` (sets `yesterday_override` to the day's stored override,
`sessions: None`); tests beside them.

**Interfaces — produces:**
```rust
// eod::drafts
pub fn update_content(store: &Store, draft_id: i64, draft: &EodDraft) -> Result<bool, StoreError>; // keeps finalized_at
pub enum RefSource { Override, Finalized { draft_id: i64, finalized_at_ms: Millis } }
pub fn effective_yesterday_ref(store: &Store, day: NaiveDate) -> Result<Option<(String, RefSource)>, StoreError>;
pub fn set_yesterday_override(store: &Store, day: NaiveDate, text: &str) -> Result<(), StoreError>; // key "yesterday_ref_override/YYYY-MM-DD"; blank text clears
pub fn clear_yesterday_override(store: &Store, day: NaiveDate) -> Result<bool, StoreError>;
// eod::pass2
pub fn build_input_for(store: &Store, range: &DayRange, sessions: Option<&[i64]>, never_include: Vec<String>,
    yesterday_ref: Option<String>) -> Result<Pass2Input, StoreError>; // build_input delegates with None
// eod::render
pub fn client_sections(draft: &EodDraft, projects: &[Project], group: ClientGroup) -> Vec<(String, Vec<String>)>; // non-empty sections only; render_client uses it
// session
pub struct Pass2Deps { /* existing fields */ pub yesterday_override: Option<String>, pub sessions: Option<Vec<i64>> }
Command::Regenerate                     // as_str "regenerate"
impl Session { pub async fn regenerate(&self, deps: Pass2Deps) -> Result<SummaryOutcome, SessionError>; } // idle only
// capture::frames
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct BatchProgress { pub resolved: usize, pub total: usize }
pub fn batch_progress(store: &Store, session_id: i64) -> Result<BatchProgress, StoreError>; // resolved = done|failed|failed_permanent
// reports::sessions
#[derive(Debug, Clone, PartialEq, Eq)] pub struct SessionSpan { pub id: i64, pub started_at_ms: Millis, pub ended_at_ms: Option<Millis> }
pub fn day_sessions(store: &Store, day: &DayRange) -> Result<Vec<SessionSpan>, StoreError>; // overlapping the day, oldest first
```
Rules: `effective_yesterday_ref(day)` = the override for `day` when set, else `reference_text` of
`yesterday_ref(day)`. `build_input_for` with `Some(ids)` keeps events and tasks whose `session_id` is in `ids`
plus manual rows with NULL `session_id`. Stop and Regenerate use `deps.yesterday_override` when `Some`, else the
finalized reference, and `deps.sessions` (None = all; Stop passes None). `regenerate` refuses any phase but idle
(`InvalidTransition { command: Regenerate }`), builds the input without the lock, runs `run_pass2`, and on
success inserts a new draft row (`yesterday_ref` column = the text used) and records the calls with its draft id;
`NothingRecorded` writes nothing; `Failed(e)` keeps every row; `deps.cancel` ends it at any await with
`Cancelled` and writes nothing. Pass 2 still never runs on hidden rows (unchanged `build_input` rule).

**Tests:** `update_content_keeps_the_finalized_mark`; `override_wins_then_the_finalized_ref`; `blank_override_clears`;
`build_input_for_keeps_selected_sessions_and_unsessioned_manual_tasks`; `client_sections_omit_empty_and_group_by_project_with_other`;
`regenerate_is_refused_unless_idle` (recording and summarizing); `regenerate_writes_a_new_row_with_the_override_ref`
(FakeLlmClient with a recorded pass-2 reply; the request text contains the override; the row's `yesterday_ref`
equals it; the old row stays); `cancelled_regenerate_writes_nothing`; `regenerate_records_pass2_calls_with_the_draft_id`;
`stop_uses_override_and_session_filter`; `stop_after_midnight_summarises_the_new_day_only` (Review Focus 2: a
session started 23:30 day 1, Stop at 00:05 day 2 with `DayRange` of day 2 → the input holds only the 00:00-00:05
part); `batch_progress_counts_resolved_batches`; `day_sessions_overlap_the_day`.

- [ ] Write the tests (`cargo test -p worklens-core --features tokio`); see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(core): draft edits, Yesterday's Ref override, Merge Day and Regenerate`.

### Task 4: Report Studio, Copy for Email, Export Markdown, finalize and Unmark

Spec: T11b, T30 finalize part (D10/D2: toast "Copied · saved as today's final", header "Finalized 17:42 ·
Unmark", Unmark clears every row of the day), state matrix Live Workspace loading/partial/error/success rows,
reviewing mode (Client view default, By Status default), motion D12 draft reveal, Section 2 ClipboardError
("Couldn't reach the clipboard; copy from here"), Section 4 Copy/Regenerate/Yesterday's Ref rows, project mapping
(325-330: drag unassigned time onto a project writes a rule), CEO R-PDF D5 (export bar = Copy for Email + Export
Markdown + Mark as sent), carry-forward S2 Task 14 (never render Markdown output as HTML).

**Files:** create `apps/desktop/src-tauri/src/{clipboard.rs,commands/studio.rs}`,
`apps/desktop/src/studio/{ReportStudio.tsx,DraftView.tsx,DraftEditor.tsx,PersonalView.tsx,ExportBar.tsx,
RegeneratePanel.tsx,ClipboardFallback.tsx}` (+ tests); modify `StudioRail.tsx`, `LiveWorkspace.tsx`, `core.rs`
(`clipboard`, regenerate slot), `lib.rs` (clipboard plugin), `Cargo.toml`, `package.json`,
`capabilities/default.json` (`dialog:allow-save`; the clipboard is written from Rust and needs no JS permission), `commands/mod.rs`,
`ipc/{types,commands}.ts`, `copy.ts`.

**Interfaces — consumes:** Task 3; core `drafts::{latest_draft, finalize, unfinalize, yesterday_ref}`,
`render::{render_client, render_personal, ClientGroup, Format}`, `pass2::build_input_for`,
`rules::project::{insert_rule, RuleKind, RuleMode}`, `rules::browser_title::sanitize_title_pattern`.
**Interfaces — produces:**
```rust
pub trait Clipboard: Send + Sync { fn write_html(&self, html: &str, text: &str) -> Result<(), String>; }
pub struct TauriClipboard(pub tauri::AppHandle);   // ClipboardExt::clipboard().write_html(html, Some(text))
#[derive(Deserialize, Clone, Copy)] #[serde(rename_all = "lowercase")] pub enum ViewKind { Client, Personal }
#[derive(Deserialize, Clone, Copy)] #[serde(rename_all = "lowercase")] pub enum GroupKind { Status, Project }
pub async fn get_studio(core: &AppCore) -> Result<StudioView, CommandError>;
pub async fn get_client_sections(core: &AppCore, draft_id: i64, group: GroupKind) -> Result<Vec<SectionView>, CommandError>;
pub async fn get_personal(core: &AppCore, draft_id: i64) -> Result<PersonalView, CommandError>;
pub async fn save_draft(core: &AppCore, draft_id: i64, done: Vec<ItemView>, in_progress: Vec<ItemView>, up_next: Vec<ItemView>) -> Result<(), CommandError>;
pub async fn regenerate(core: &Arc<AppCore>, sessions: Option<Vec<i64>>) -> Result<(), CommandError>;
pub async fn cancel_regenerate(core: &AppCore) -> Result<(), CommandError>;
pub async fn set_yesterday_ref(core: &AppCore, text: String) -> Result<(), CommandError>;
pub async fn reset_yesterday_ref(core: &AppCore) -> Result<(), CommandError>;
pub async fn copy_for_email(core: &AppCore, draft_id: i64, view: ViewKind, group: GroupKind) -> Result<CopyResult, CommandError>;
pub async fn export_markdown(core: &AppCore, draft_id: i64, view: ViewKind, group: GroupKind, path: PathBuf) -> Result<(), CommandError>;
pub async fn mark_as_sent(core: &AppCore, draft_id: i64) -> Result<(), CommandError>;
pub async fn unmark_today(core: &AppCore) -> Result<(), CommandError>;
pub async fn summary_progress(core: &AppCore) -> Result<Option<BatchProgress>, CommandError>; // Some only while summarizing
pub async fn assign_title(core: &AppCore, title: String, project_id: i64) -> Result<(), CommandError>; // title/substring rule from sanitize_title_pattern(app "", title, 1024)
```
DTOs (camelCase): `StudioView { day, draft: DraftView | null, regenerating: bool, yesterdayRef: { text, source:
"override" | "finalized", finalizedAtMs: number | null } | null, sessions: SessionSpan[] }`, `DraftView { id,
createdAtMs, finalizedAtMs, done: ItemView[], inProgress: ItemView[], upNext: ItemView[], projects: {id, name}[] }`,
`ItemView { text, projectId: number | null }`, `SectionView { heading, bullets: string[] }`, `PersonalView {
projects: { id: number | null, name, minutes, percent }[], unassignedTitles: string[], hiddenMinutes,
awayMinutes, workMinutes }` (from `build_input_for` of the day; `unassignedTitles` = the Unassigned summary's
`top_titles`), `CopyResult { copied: boolean, text: string | null }`.
Behaviour: Copy renders HTML and plain text with core `render_client`/`render_personal` (`Format::Html` and
`Format::Text`) for the view on screen and writes both; success → `finalize(draft, now)` and the frontend toast
"Copied · saved as today's final"; a clipboard error → `{copied: false, text}`, nothing finalized, and the
export bar shows `ClipboardFallback` (an inline read-only, pre-selected textarea under "Couldn't reach the
clipboard; copy from here" with [Mark as sent]) — decision: an inline panel, since the modal is reserved for
data-safety choices. Export Markdown: frontend `save({ defaultPath: "worklens-{YYYY-MM-DD}.md", filters: [{ name:
"Markdown", extensions: ["md"] }] })` from `@tauri-apps/plugin-dialog`, then `export_markdown` writes
`Format::Markdown` and finalizes → toast "Exported · saved as today's final" (decision: the spec's "same toast"
names the action that happened). Mark as sent → finalize → toast "Marked as sent · saved as today's final".
The draft header shows, sage-ink, "Finalized {HH:MM} · " + quiet [Unmark] (→ `unmark_today`). `regenerate`
cancels and awaits a running regenerate first, refuses (`invalid_transition`) while not idle, spawns
`session.regenerate(pass2_deps(today) + override + sessions)` and emits `Summary{source: "regenerate"}`.
Studio UI: reviewing mode shows `Segmented` "Client | Personal" (Client default) and, for Client, "By Status |
By Project" (By Status default), rendered from `get_client_sections` as React text nodes; sections use
`wl-reveal` with `--wl-stagger` 0, 1, 2 (40 ms apart) on first appearance after a Stop. [Edit] switches to
`DraftEditor` (three status lists of text inputs, add/remove item, [Save] → `save_draft`; Copy is disabled while
unsaved edits exist). Personal view: project rows "name · {duration} · {percent}", "Hidden {duration}", "Away
{duration}"; each unassigned title is a draggable chip (HTML5 drag onto a project row) and has an "Assign to…"
select (keyboard path) → `assign_title` → toast "Rule saved". `RegeneratePanel`: Yesterday's Ref textarea (from
`yesterdayRef`, saved on blur via `set_yesterday_ref`) with "Reset to finalized" when the source is override;
when the day has more than one session, a "Merge Day" list of `CircularCheckbox` rows "{HH:MM}–{HH:MM}" (all
checked by default); [Regenerate]. Rail while summarizing: "Summarising · batch {resolved} of {total}"
(`aria-live=polite`, polled every 1 s; "Summarising · writing the draft" once all are resolved) with [Cancel] →
`cancel_summary`. Regenerating: draft dimmed (`opacity .5`) under a ribbon "Regenerating…" with [Cancel]; Copy,
Export and Mark as sent disabled. Failed pass 2 (`summary.outcome == "failed"`): the last draft stays and an
inline notice "Couldn't summarise. Your events are safe." [Retry] (→ `regenerate(null)`). Nothing recorded:
Task 2's empty rail. Shortcut: `useShortcut("copyForEmail", copy)` while a draft is shown and Copy is enabled.

**Tests:** Rust (fake `Clipboard`): `copy_writes_html_and_text_and_finalizes`; `clipboard_failure_offers_the_text_and_does_not_finalize`
(Review Focus 4); `export_writes_markdown_then_finalizes` (temp dir); `mark_as_sent_finalizes`;
`unmark_clears_every_row_of_today` (two finalized rows → none; Yesterday's Ref tomorrow falls back to the earlier
day); `second_regenerate_cancels_the_first_and_leaves_one_row` (Review Focus 3; FakeLlm first reply blocked);
`regenerate_is_refused_while_summarizing`; `summary_progress_only_while_summarizing`;
`assign_title_writes_a_title_substring_rule`; `client_html_never_contains_clock_times` (golden draft from the
core fixtures, regex `\d{1,2}:\d{2}` absent in Client HTML and text). vitest: `reviewing opens Client by status`;
`Personal toggle shows durations`; `By Project groups with Other`; `Copy toast names the finalization and the
header gains Finalized HH:MM · Unmark`; `Unmark calls unmark_today and removes the mark`; `Copy disabled while
regenerating and while edits are unsaved`; `clipboard fallback panel shows selectable text and Mark as sent`;
`export uses the dialog path and toasts`; `progress line reads batch k of n and Cancel calls cancel_summary`;
`failed summary keeps the draft and offers Retry`; `Yesterday's Ref saves on blur and Reset appears for an
override`; `Merge Day sends the checked session ids`; `drag and select both assign an unassigned title`;
`Ctrl+Shift+C copies only when a draft is shown`; `reduced motion turns the reveal into a fade`; `renders a
golden draft as text nodes` (no `innerHTML` with tags from the draft).

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): Report Studio with export, finalize and Unmark`.

### Task 5: Extension settings over D-Bus (hidden apps list, unhide, idle threshold)

Spec: GNOME Shell extension (352-391: `hidden_apps` in the extension's GSettings, picker hides by `wm_class`,
own app built in and non-removable), state matrix Privacy "hidden apps" and Settings § Capture "idle threshold"
(1-30 min, default 5), audit line "hide/unhide app" (S7), carry-forward S4 Task 6 ("rely on the extension's
hidden-apps GSettings across restarts"). Decision: the extension stays the single source of truth for hidden
apps; the app reads and writes it over D-Bus instead of keeping a second list.

**Files:** modify `extensions/gnome-shell/{dbus.xml,extension.js,lib/policy.js,lib/dbus-service.js,
lib/dbus-interface.js,tests/policy.test.js,tests/dbus-interface.test.js}`, `crates/platform/src/{lib.rs,types.rs}`,
`crates/platform-linux-gnome/src/{protocol.rs,client.rs,testing.rs}`, `crates/platform-linux-gnome/tests/contract.rs`,
`apps/desktop/src-tauri/src/testing.rs` (FakePlatform settings).

**Interfaces — produces:**
- D-Bus: `GetSettings(s token) -> (s json)` returning `{"hiddenApps": [..], "idleThresholdMinutes": n}` and
  `SetSettings(s token, s json) -> (b ok)` taking a partial `{"hiddenApps"?: [..], "idleThresholdMinutes"?: n}`;
  both caller-checked like `PickWindow` (`AccessDenied` otherwise). `INTERFACE_VERSION` becomes 2 in
  `policy.js` and `protocol.rs` (an installed v1 extension reports `TooOld`, which S6a shows as "Update the
  WorkLens extension (need interface 2)").
- `policy.js`: `settingsPatch(current: {hiddenApps: string[], idleThresholdMinutes: number}, patchJson: string)
  -> {ok: true, hiddenApps?: string[], idleThresholdMinutes?: number} | {ok: false, error: "BadArgs", message}`
  — `hiddenApps` must be an array of strings, deduplicated, entries `pickCandidate` would reject are dropped,
  `com.nadelacruz.worklens` is never stored (always hidden anyway); `idleThresholdMinutes` an integer 1..30.
- Rust:
```rust
#[derive(Debug, Clone, PartialEq, Eq)] pub struct ExtensionSettings { pub hidden_apps: Vec<String>, pub idle_threshold_minutes: u32 }
#[derive(Debug, Clone, PartialEq, Eq, Default)] pub struct ExtensionSettingsPatch { pub hidden_apps: Option<Vec<String>>, pub idle_threshold_minutes: Option<u32> }
// Platform (default methods: Err(CaptureError::Backend("unsupported".into())))
fn extension_settings(&self) -> BoxFuture<'_, Result<ExtensionSettings, CaptureError>>;
fn set_extension_settings<'a>(&'a self, patch: &'a ExtensionSettingsPatch) -> BoxFuture<'a, Result<(), CaptureError>>;
```
**Tests:** gjs `settingsPatch` cases (valid partials, non-array, non-string entry, own app dropped, duplicates,
threshold 0/1/30/31, non-integer) and `dbus-interface` lists the two methods; contract
`get_and_set_extension_settings_round_trip` (fake extension mirrors the GSettings), `settings_calls_need_the_paired_caller`,
`v1_extension_reports_too_old`; platform unit `default_extension_settings_are_unsupported`.

- [ ] Write the tests (`gjs -m extensions/gnome-shell/tests/run.js`, `cargo test -p worklens-platform-linux-gnome --test contract`); see them fail.
- [ ] Implement; run the checks; add to `docs/probes/desktop-manual.md`: "reinstall the extension zip
      (`extensions/gnome-shell/pack.sh`) and log out and in; the Privacy view lists hidden apps".
- [ ] Commit `feat(extension): read and write hidden apps and the idle threshold over D-Bus`.

### Task 6: Privacy & Browser Rules

Spec: T12, information architecture Privacy order (453-454), state matrix Privacy rows (517-522), pairing (397-407),
hand-off items 6-7 and its Follow-up (supersede warning; Revoke and Rename copy; UnsupportedBrowser copy;
install via the sidecar and `status --json`), carry-forward S5 Task 1 (Rename = re-pair; unmapped browser pending
rows; WrongBrowser), S4 Task 6 (picker `hide_app` needs the local DayRange; decide browser rows), S4 final fix
wave (picker copy: forward-only), security T10 (substring/glob default, regex opt-in, 1 KB limit, compile error
shown), project mapping (325-330), LLM pipeline "never include", state matrix "picker hand-off".

**Files:** create `crates/core/src/projects.rs`, `apps/desktop/src-tauri/src/{helper.rs,commands/privacy.rs}`,
`apps/desktop/src/privacy/{HelperStrip.tsx,PairingList.tsx,PairingRow.tsx,HiddenApps.tsx,RulesEditor.tsx,
NeverInclude.tsx}` (+ tests); replace `apps/desktop/src/views/Privacy.tsx`; modify `crates/core/src/{lib.rs,
rules/project.rs,session/mod.rs,session/wiring.rs}`, `commands/mod.rs`, `core.rs` (CLI path), `ipc/*`, `copy.ts`.

**Interfaces — produces:**
```rust
// core::projects
pub enum ProjectError { Invalid(&'static str), Duplicate(i64), Store(StoreError) }        // thiserror
pub fn list(store: &Store) -> Result<Vec<Project>, StoreError>;                           // archived = 0, by name
pub fn create(store: &Store, name: &str) -> Result<i64, ProjectError>; // trimmed, 1..=80 chars: "Name the project" / "80 characters at most"; same name any case → Duplicate(id)
// core::rules::project
pub struct RuleRow { pub id: i64, pub pattern: String, pub kind: RuleKind, pub mode: RuleMode, pub project_id: i64 }
pub fn list_rule_rows(store: &Store) -> Result<Vec<RuleRow>, StoreError>;
pub fn delete_rule(store: &Store, id: i64) -> Result<bool, StoreError>;
// desktop helper.rs
pub fn cli_path() -> PathBuf; // $WORKLENS_CLI, else `worklens` beside current_exe (the S8 sidecar), else "worklens" on PATH
#[derive(Serialize, Deserialize, Clone)] #[serde(rename_all = "camelCase")]
pub struct HelperStatus { pub app_version: String, pub host_version: Option<String>, pub browsers: Vec<HelperBrowser> }
#[derive(Serialize, Deserialize, Clone)] pub struct HelperBrowser { pub family: String, pub state: String /* installed|missing|outdated */, pub reason: Option<String> }
pub async fn helper_status(cli: &Path) -> Result<HelperStatus, CommandError>;   // `browser-helper status --json`, 10 s timeout
pub async fn install_helper(cli: &Path) -> Result<HelperStatus, CommandError>;  // `browser-helper install`, then status
// commands/privacy.rs
pub async fn get_privacy(core: &AppCore) -> Result<PrivacyView, CommandError>;
pub async fn approve_profile(core: &AppCore, id: i64) -> Result<PairingState, CommandError>; // UnsupportedBrowser → code "unsupported_browser"
pub async fn ignore_profile(core: &AppCore, id: i64) -> Result<PairingState, CommandError>;
pub async fn revoke_profile(core: &AppCore, id: i64) -> Result<PairingState, CommandError>;
pub async fn install_browser_helper(core: &AppCore) -> Result<HelperStatus, CommandError>;
pub async fn pick_window_to_hide(core: &AppCore) -> Result<Option<String /* app label */>, CommandError>;
pub async fn unhide_app(core: &AppCore, wm_class: String) -> Result<Vec<String>, CommandError>;
pub async fn add_rule(core: &AppCore, pattern: String, kind: RuleKindDto, mode: RuleModeDto, project: ProjectChoice) -> Result<RuleRowView, CommandError>;
// RuleKindDto "url"|"title"|"app", RuleModeDto "substring"|"glob"|"regex" (serde, mapped to core); ProjectChoice {existing: id} | {new: name}
pub async fn delete_rule(core: &AppCore, id: i64) -> Result<(), CommandError>;
pub async fn set_never_include(core: &AppCore, lines: Vec<String>) -> Result<Vec<String>, CommandError>; // trimmed, blanks dropped, ≤ 50 lines of ≤ 200 chars
```
`PrivacyView { helper: HelperStatus | null (CLI missing), pairing: PairingState, hiddenApps: string[] | null
(extension unavailable), rules: RuleRowView[], projects: {id, name}[], neverInclude: string[] }`;
`ProjectChoice = { existing: number } | { new: string }`. Core also gains `Session::set_hidden_apps(&self, apps:
Vec<String>)` (replaces the in-memory set, rewrites no rows); the desktop calls it with the extension's list after
each `Link(Paired)` and each `get_privacy`, so the browser-family rule below survives restarts (S4 Task 6: the
extension's GSettings is the persistent list). Core change in `Session::hide_app`/`unhide_app`
(decision on the S4 question): hiding a browser class (one with a `browser_family`) also hides that family's
browser-source rows in the same window of time (title and URL NULL, reason `hidden_app`), and while it is
hidden `on_extension` drops events of that family (stores nothing, returns `None`); `unhide_app` re-allows
them — so a hidden browser's tab titles never reach pass 2. `pick_window_to_hide` sets `Condition::Picking`,
awaits `platform.pick_window()`, always clears `Picking`, and on `Ok(class)` calls `session.hide_app(&class,
&today)` and returns `app_label(class)`; `Timeout` → `Ok(None)`. `unhide_app` writes the extension list minus
the class (`set_extension_settings`) and calls `session.unhide_app`. Every pairing action re-emits the pairing
state. RuleError copy: Empty "Enter a pattern", TooLong "1,024 bytes at most", InvalidRegex(m) "Invalid regex:
{m}".
View (sections with ids `privacy-helper`, `privacy-profiles`, `privacy-hidden-apps`, `privacy-rules`,
`privacy-never-include`, in that order):
- Helper strip: no helper or every browser `missing` → "Browser helper not installed" [Install helper];
  installed but no connected host → "Helper not connected" [Install helper]; otherwise "Helper connected ·
  {browsers}"; any `wrongBrowser` → "Pairing failed" with "Open the WorkLens extension's options and choose
  Reset pairing" (decision: [Re-pair] would have nothing to do app-side).
- Profiles asking to pair: `PairingRow` = browser · profile · first seen (mono "24 Oct 10:42") · [Approve]
  [Ignore]; `supported == false` → "{browser} isn't supported yet, so this profile can't be approved." and
  Approve disabled; `supersedes != null` → before Approve, the row shows "Approving replaces the existing
  “{name}” profile of {browser}"; Approve → toast "{profile} approved". Approved rows: sage dot, read-only
  "Rename in the extension" (title "Renaming in the extension asks to pair again under the new name"), [Revoke] →
  modal "Revoke {profile}?" body "To pair this profile again, open the WorkLens extension's options and choose
  Reset pairing" [Revoke] [Cancel] (tone coral). Ignored: a collapsed "Ignored ({n})" list with [Approve].
  Empty: "Name your work profile in the browser extension and it will appear here." Names ellipsise on one line.
- Hidden apps: rows with [Unhide]; [Choose window to hide] (note "Hiding applies from now on; reports already
  summarised keep their tasks."); empty "Nothing hidden yet" [Choose window to hide]; extension unavailable →
  the list is replaced by "Needs the WorkLens GNOME extension."; success toast "{app} hidden".
- Project rules: rows "pattern · kind · mode · project" + delete; add form: pattern, kind (URL, Title, App),
  "Use a regular expression" checkbox (regex is opt-in) else a Substring/Glob segmented control, project select
  with "New project…" name field; errors inline; success toast "Rule saved"; empty "No project rules yet. Drag
  unassigned time onto a project in the Report Studio and a rule is written for you."
- Never include: textarea, one instruction per line, [Save] → toast "Saved"; helper text "WorkLens tells the
  model never to include these in a report."

**Tests:** core `projects_create_validates_and_reports_duplicates`; `rule_rows_round_trip_and_delete`;
`hiding_a_browser_hides_its_family_rows_and_drops_its_events`; `unhide_re_allows_the_family`;
`set_hidden_apps_restores_the_family_rule_without_touching_rows`. desktop (stub CLI
scripts in a temp dir, unix): `helper_status_parses_status_json`; `missing_cli_gives_null_helper`;
`install_runs_install_then_status`; `approve_unsupported_maps_to_unsupported_browser`;
`approve_supersedes_and_re_emits_pairing`; `pick_sets_and_clears_picking_and_hides_for_today`;
`pick_timeout_hides_nothing`; `unhide_writes_the_extension_list_and_core`; `invalid_regex_returns_its_message`;
`never_include_is_trimmed_and_bounded`. vitest: `strip states (not installed, not connected, connected,
pairing failed)`; `pairing row shows supersede warning before Approve`; `unsupported row disables Approve with
the copy`; `Revoke asks with the consequence sentence`; `approve toasts the profile`; `pairing rows ellipsise
long names` (Review Focus 1); `hidden apps empty, list, unhide, extension unavailable`; `picker toast names the
app`; `rule form: regex opt-in, inline error, new project`; `empty rules copy`; `never include saves lines`;
`sections render in order with their anchors`.

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): Privacy & Browser Rules view`.

### Task 7: Settings sections — OpenRouter, Browser helper, Capture

Spec: information architecture Settings (461-465), state matrix Settings rows (533-536; Test key lines, per-browser
rows with [Install] / [Reinstall (helper outdated)]), eng review 2 D7/R15 (`key_info`, four lines), D10/R21
(Test key success resumes capture), SECRETS D8 (key only in the keystore), capture policy (cadence 30-300 s,
V1 scale/quality), AFK (idle threshold 1-30 min), Section 4 nothing; the Diagnostics section stays S7's (T13).

**Files:** create `apps/desktop/src-tauri/src/commands/settings.rs`, `apps/desktop/src/settings/{OpenRouter.tsx,
BrowserHelper.tsx,Capture.tsx}` (+ tests); modify `settings/registry.tsx`, `crates/core/src/session/mod.rs`
(`set_capture_period_ms`), `commands/mod.rs`, `ipc/*`, `copy.ts`.

**Interfaces — produces:**
```rust
pub async fn get_openrouter(core: &AppCore) -> Result<OpenRouterView, CommandError>; // { hasKey, keyVerified, model, fallbackModels } — never the key
pub async fn set_api_key(core: &AppCore, key: String) -> Result<OpenRouterView, CommandError>;
pub async fn test_key(core: &AppCore) -> Result<KeyTest, CommandError>;
pub async fn set_models(core: &AppCore, model: String, fallback_models: Vec<String>) -> Result<OpenRouterView, CommandError>;
pub async fn get_capture_settings(core: &AppCore) -> Result<CaptureSettingsView, CommandError>; // scale, quality, periodS, idleMinutes: Option<u32>
pub async fn set_capture_settings(core: &AppCore, v: CaptureSettingsView) -> Result<CaptureSettingsView, CommandError>;
#[derive(Serialize)] #[serde(tag = "result", rename_all = "camelCase")]
pub enum KeyTest { Works { usage_usd: f64, limit_usd: Option<f64> }, Rejected, Unreachable }
// core::session
impl Session { pub async fn set_capture_period_ms(&self, ms: u64) } // used from the next start; the running recording keeps its cadence
```
Behaviour: `set_api_key` trims; empty → validation "Paste your OpenRouter key"; `keystore.set(OpenRouterApiKey)`
(Unavailable → code `keystore`, inline "Keystore locked; the key wasn't saved"), `llm.set(new client)`,
`key_verified = false`, clear `ApiKey{missing}` and `resume_capture(KeyMissing)`. `test_key`: `llm.key_info()`;
`Ok` → `Works`, `key_verified = true`, clear `ApiKey` and `CreditsExhausted`, `resume_capture(KeyRejected)`
and `(KeyMissing)`; `Err(Unauthorized)` → `Rejected`, `key_verified = false`; any other error → `Unreachable`.
Lines (exact): "Key works · ${usage 2dp} of ${limit 2dp} used" / "Key works · no spending limit" (sage-ink),
"Key rejected" (coral-ink), "Couldn't reach OpenRouter" [Retry]. The key field is a password input that never
shows a stored key ("Key saved" + [Replace]). Model field (default "google/gemini-2.5-flash", hint "Any
OpenRouter vision model id") and "Fallback models" (comma-separated). Browser helper section: one row per
detected browser (labels Chromium, Brave, Google Chrome, Firefox, Zen) with a status dot (sage installed,
marigold missing/outdated) and [Install] (missing) / [Reinstall (helper outdated)] (outdated), both calling
`install_browser_helper`; no browsers → "No supported browser found." Capture: "Frame scale" 10-100 %
(default 60), "JPEG quality" 30-95 (70), "Capture every" 30-300 s (60), "Idle after" 1-30 min (5; via
`platform.set_extension_settings`; disabled with "Needs the WorkLens GNOME extension." when unavailable); inline
errors are core `AppSettings::validate` messages; [Save] → toast "Saved".

**Tests:** Rust (FakeLlmClient `push_key_info`): `test_key_works_with_and_without_limit_and_resumes_capture`;
`test_key_rejected_on_401`; `test_key_network_error_is_unreachable_not_rejected` (Review Focus 5: 503 and
Network → Unreachable, capture still paused); `set_api_key_saves_to_the_keystore_and_never_returns_it` (view
JSON has no key field); `keystore_locked_key_save_reports_keystore`; `capture_settings_validate_and_apply_next_start`
(period used by the next `start`, not the running one); `idle_threshold_goes_to_the_extension`. vitest:
`the four Test key lines and their ink tokens`; `Retry re-tests`; `stored key is never shown`; `browser rows show
Install and Reinstall (helper outdated)`; `capture inline errors at the bounds`; `idle field disabled without
the extension`.

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): OpenRouter, browser helper and capture settings`.

### Task 8: First-run checklist and the Start soft lines

Spec: T29, first-run checklist D8 (543-564) with R11 (step 3 = manifest file check through `status --json`),
R22 (step 2 copy, 5 s bus poll), D10 (second Start line), R16 (pairing subscribe-then-snapshot), state matrix
Live Workspace first-run row, user flow first lines.

**Files:** create `apps/desktop/src-tauri/src/commands/setup.rs`, `apps/desktop/src/live/{FirstRun.tsx,
StartNotes.tsx}` (+ tests); modify `SessionCard.tsx` (slots wired), `LiveWorkspace.tsx`, `settings/registry.tsx`
("Show setup checklist" link under OpenRouter), `commands/mod.rs`, `ipc/*`, `copy.ts`.

**Interfaces — produces:**
```rust
pub async fn get_setup(core: &AppCore, include_helper: bool) -> Result<SetupState, CommandError>;
#[derive(Serialize)] #[serde(rename_all = "camelCase")]
pub struct SetupState { pub has_key: bool, pub key_verified: bool, pub extension: &'static str /* connected|missing|not_paired|too_old|unsupported */,
    pub helper: Option<HelperStatus>, pub browsers: Vec<SetupBrowser>, pub approved_count: usize }
#[derive(Serialize)] #[serde(rename_all = "camelCase")]
pub struct SetupBrowser { pub family: String, pub manifest_installed: bool, pub host_connected: bool, pub requested: bool }
// host_connected / requested compare browser_family(cli family) with browser_family(host browser / profile browser)
```
Steps (green rule): 1 "OpenRouter key" — `keyVerified` ([Add key] → `openSettings("openrouter")`); 2 "GNOME
extension" — `extension == "connected"`, [Download zip] (`open_link("extension_release")`) and "Install the
zip, then log out and back in (GNOME Wayland loads new extensions at login)", polled every 5 s while red; 3
"Browser helper" — every detected browser `installed` ([Install helper] → `install_browser_helper`); 4 one row
per detected browser "Name your work profile in {Browser}" with "Open the WorkLens extension's options in
{Browser}, name the profile and tick “This is my work profile”." — green when `hostConnected && requested`
(decision: no deep link, browsers refuse external navigation to extension pages); 5 "Approve it here" — the
Task 6 `PairingRow`s inline, green when `approvedCount >= 1`. Steps 4-5 are hidden when no supported browser is
detected. The checklist is rendered in the session card until every visible step is green, then collapses to
"Setup complete"; Settings' "Show setup checklist" re-opens it. Start notes (always with Start enabled): a
browser detected and `approvedCount == 0` → "Browser windows won't be captured until a profile is approved"
[Approve now] (scrolls to step 5 when the checklist is open, else `go("privacy", "privacy-profiles")`); step 1
red → "No API key: capture paused until one works".

**Tests:** vitest `no browser shows three steps`; `browser without an approved profile warns on Start and Approve
now jumps`; `all green collapses to Setup complete and Settings re-opens it`; `step 2 polls every 5 s only while
red` (fake timers, call count); `step 4 turns green when the host connects and a request arrives` (pairing event
after snapshot); `subscribe-then-snapshot converge for the inline pairing rows` (both orders); `no key line on
Start`; Rust `setup_maps_families_and_connection` (a `zen` host + pending Zen profile → zen row requested and
connected; chromium row neither); `setup_without_helper_skips_the_cli`.

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): first-run checklist and Start notes`.

### Task 9: API Credits & Costs with the spending cap

Spec: T14 Costs half, CEO R-COSTS D3 (chart Week/Month/Year, session table, spend cap + auto-pause, credits link),
design review D11 (one serif anchor number + one mono context line, no stat tiles; T33 amends T14), state matrix
Costs rows (523-528), D10 (spending-cap pause), notice table (spending cap ← costs, clears when the cap is raised),
carry-forward S2 final review (spend cap reads `llm_calls`; pass-2 calls carry `draft_id`), eng review 2 NOT in
scope (no OpenRouter balance line).

**Files:** modify `crates/core/src/reports/cost.rs`; create `apps/desktop/src-tauri/src/{costs.rs,commands/costs.rs}`,
`apps/desktop/src/costs/{BarChart.tsx,CostTable.tsx,CapEditor.tsx}` (+ tests); replace
`apps/desktop/src/views/Costs.tsx`; modify `pumps.rs` (cap check), `commands/mod.rs`, `ipc/*`, `copy.ts`.

**Interfaces — produces:**
```rust
// core::reports::cost
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum CostRowKind { Session, Summary }
#[derive(Debug, Clone, PartialEq)] pub struct CostRow { pub kind: CostRowKind, pub id: i64, pub started_at_ms: Millis,
    pub ended_at_ms: Option<Millis>, pub calls: usize, pub usd: f64, pub unknown_cost_calls: usize }
pub fn cost_rows(store: &Store, from_ms: Millis, to_ms: Millis) -> Result<Vec<CostRow>, StoreError>;
// pass-1 calls grouped by batches.session_id; pass-2 calls by draft_id (started = draft created_at); key_info calls excluded; newest first
// desktop costs.rs
pub async fn check_spend_cap(core: &AppCore) -> Result<(), CommandError>; // month total ≥ cap → pause_capture(SpendingCap) + set SpendingCap; below → resume + clear
pub async fn get_costs(core: &AppCore, range: ChartRange) -> Result<CostsView, CommandError>;   // ChartRange = week|month|year
pub async fn set_spend_cap(core: &AppCore, usd: f64) -> Result<CostsView, CommandError>;         // validate, save, check_spend_cap
```
`CostsView { monthUsd, capUsd, monthTokens, monthCalls, unknownCostCalls, bars: { label, usd }[], rows:
CostRowView[] }`: week = 7 daily bars Monday-first ("Mon".."Sun"), month = one bar per day of the current month
("1".."31"), year = 12 monthly bars ("Jan".."Dec"), each `reports::cost::total` over the local `DayRange`s.
`check_spend_cap` runs from `run_poll` every 60 s, after each `summary` event and after `set_spend_cap`.
View: one `<h1>` in Playfair "${monthUsd 2dp} this month" with the mono context line "of ${cap 2dp} · {tokens}
tokens · {calls} requests"; no stat cards; partial line "Cost unknown for {n} batches (no usage data
returned)" (1 → "1 batch"); first run (no calls this month): "$0.00 this month", "of $15.00", one empty bar and
"Costs appear after your first summary."; loading: hairline skeleton bars, no shimmer; `Segmented` Week | Month |
Year (Month default) over an SVG `BarChart` (bars accent, axis labels mono, `role=img` with an `aria-label`
summarising the series); `CostTable` mono columns Date · Time · Kind ("Recording" / "Summary") · Requests · Cost
("unknown" when every call lacked usage); `CapEditor` (anchor `costs-cap`, "Monthly spending cap", $ field,
[Save] → toast "Spending cap saved"); a quiet link "Open OpenRouter" (`open_link("openrouter_credits")`). The S6a
status bar's [Raise cap] lands on `costs-cap`.

**Tests:** core `cost_rows_group_by_session_and_draft_and_skip_key_info`; desktop
`reaching_the_cap_pauses_capture_and_sets_the_notice`; `raising_the_cap_clears_and_resumes`;
`bars_cover_week_month_and_year` (FakeClock in a 30-day month: 7 / 30 / 12 bars, sums equal the rows);
vitest `one h1 figure and no stat cards` (exactly one `h1`, no element with `data-stat`), `context line and
unknown-cost line, singular and plural`, `first-run state`, `skeleton while loading`, `range switch calls
get_costs`, `cap editor validates and toasts`, `Raise cap anchor focuses the field`.

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): API Credits & Costs with the spending cap`.

### Task 10: Workload & Calendar

Spec: T14 Calendar half, CEO R-CALENDAR D4 (V2.0 subset: hours per day, capacity ring, overwork alerts, project
breakdown; rates/budgets V2.1), information architecture (459-460: ring + this week's hours, grid, breakdown;
overwork is an inline notice above the grid), state matrix Calendar rows (529-532), design review Pass 1/Pass 4
remaining gaps (grid default Week; breakdown as horizontal bars), T14 verify ("`worklens day` matches the
Calendar day view").

**Files:** create `crates/core/src/reports/calendar.rs`, `apps/desktop/src-tauri/src/commands/calendar.rs`,
`apps/desktop/src/calendar/{CapacityRing.tsx,WeekGrid.tsx,MonthGrid.tsx,ProjectBreakdown.tsx}` (+ tests); replace
`apps/desktop/src/views/Calendar.tsx`; modify `reports/mod.rs`, `commands/mod.rs`, `ipc/*`, `copy.ts`.

**Interfaces — produces:**
```rust
#[derive(Debug, Clone, PartialEq, Eq)] pub struct AwayBlock { pub start_ms: Millis, pub end_ms: Millis }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct ProjectMinutes { pub project_id: Option<i64>, pub name: String, pub minutes: i64 }
#[derive(Debug, Clone, PartialEq, Eq)] pub struct DaySummary { pub day: NaiveDate, pub work_minutes: i64, pub hidden_minutes: i64,
    pub away: Vec<AwayBlock>, pub projects: Vec<ProjectMinutes> }
pub fn day_summary(store: &Store, day: &DayRange, now_ms: Millis) -> Result<DaySummary, StoreError>;
// minutes from pass2::build_input(store, day, vec![], None) (same rules as the Personal view), away = afk rows clipped to the day
pub const OVERWORK_DAY_MINUTES: i64 = 600;
pub async fn get_calendar(core: &AppCore, mode: GridMode /* week|month */, anchor: String /* YYYY-MM-DD */) -> Result<CalendarView, CommandError>;
```
`CalendarView { mode, days: DaySummaryView[], weekMinutes, capacityHours, overwork: { kind: "week" | "day";
minutes: number; day: string | null } | null, projects: ProjectMinutes[] (summed over the grid) }`.
View: `CapacityRing` (SVG ring, this week's hours over `weekly_capacity_hours`, centre serif "{h} h", mono "of
{capacity} h"); `Segmented` Week | Month (Week default); week grid = 7 Monday-first day columns with work blocks
and hairline-striped away blocks labelled "away {n} min"; month grid = day cells with the day's hours; overwork
inline notice above the grid: week over capacity → "Over capacity: {h} h tracked this week against {capacity}
h"; a day over 10 h → "Long day: {h} h on {Weekday}"; `ProjectBreakdown` horizontal bars with mono minutes
(Pass 4 preference); first week (no tracked day): ring at 0 with "No tracked days yet · this week fills in as you
record" and only today's cell populated; previous/next arrows move the anchor.

**Tests:** core `day_summary_matches_render_day` (seeded day: the sum of non-Hidden non-Away line durations of
`events::render_day` equals `work_minutes`); `a_row_across_midnight_splits_between_days` (Review Focus 2);
`away_blocks_are_clipped_to_the_day`; `seeded_month_totals` (FakeClock, 20 working days via `EventLog`);
desktop `overwork_week_and_day_detection` (41 h week with capacity 40; an 11 h day); vitest `first-week ring at 0
with copy`, `away block label`, `overwork notice above the grid`, `week default and month toggle`, `breakdown
bars are proportional`, `ring has an accessible name`.

- [ ] Write the tests; see them fail.
- [ ] Implement; run the checks.
- [ ] Commit `feat(desktop): Workload & Calendar`.

### Task 11: State coverage, accessibility pass and the manual checklist

Spec: T15 (every state-matrix cell in the system's voice, mapped to its primitive, accessibility notes; verify:
every state reachable in vitest, Orca on Live Workspace), layout and keyboard (roles and live regions, focus
ring everywhere), Section 11 state coverage table, design review Pass 6.

**Files:** create `docs/design-states.md`, `apps/desktop/src/components/EmptyState.tsx` (adopted by the empty
cells built in Tasks 2, 6, 9, 10), `apps/desktop/src/states.test.tsx`, `apps/desktop/src/a11y.test.tsx`; modify
`docs/probes/desktop-manual.md` (S6b section), views as the tests require.

**Interfaces — produces:** `EmptyState({ headline, body?, actions?, mono? })`; `docs/design-states.md` with
one row per state-matrix cell: screen · state · location · headline/body/CTA (the copy constants' names in
`copy.ts`, not Stitch text) · primitive · component · test name, plus the accessibility notes (focus ring
token, roles, live regions, contrast pairs file).
**Tests:** `states.test.tsx` — table-driven over every cell of the state matrix (Live Workspace first-run, empty,
loading, partial, error ×4 kinds, success, evidence ×8, crash, feed rows ×3, validation, picker hand-off, close
while recording; Privacy first-run, empty ×2, partial, error ×2, success; Costs first-run, loading, partial,
error, success; Calendar first-week, partial, success; Settings first-run ×4 lines, error rows), each rendered
from bridge-mock fixtures and asserting its exact copy and primitive (status bar / toast / modal / inline);
`a11y.test.tsx` — status bar `role=status`; modal `role=dialog`, focus trapped and returned; segmented controls
`radiogroup` with arrow keys; checklist and Merge Day checkboxes `role=checkbox`; feed `role=list` with the
folded label; evidence line and batch progress `aria-live=polite`; every button, link, input and select in each
rendered view carries `wl-focus`; Tab order in Live Workspace follows the IA rank.
`docs/probes/desktop-manual.md` S6b section: Orca pass on Live Workspace (status bar, evidence line, batch
progress, folded hidden rows announced); a Zen work profile named → checklist step 4 green within one 5 s poll;
the picker flow (status bar, toast, row hidden from now on); Install helper from Settings then `worklens
browser-helper status`; Copy for Email pasted into a mail client keeps headings and bullets (HTML) and a plain
editor gets text; Copy with no clipboard manager shows the fallback panel; Export Markdown through the GTK file
chooser; one screenshot per screen at 1440 and 1024 px for the S6b PR.

- [ ] Write the tests; see the missing cells fail.
- [ ] Fill the gaps; write the docs; run the checks.
- [ ] Commit `test(desktop): every state-matrix cell reachable; accessibility roles pinned`.

## Carry-forward obligations — where they land

- Hand-off 6 (lists, actions, UnsupportedBrowser copy, supersede warning, Revoke and Rename copy) → Task 6; 7
  (install/reinstall via the sidecar, `status --json`) → Tasks 6-7 (the installer stays a CLI call; moving it
  into a library stays deferred per the S5 ruling); Follow-up "warn before Approve when superseded" → Task 6.
- S5 Task 1 (Rename = re-pair; unmapped-browser pending rows; WrongBrowser for diagnostics) → Task 6 (S6a
  collects `wrongBrowser`).
- S4 Task 6 (picker `hide_app` with the local DayRange; whether it hides browser rows) and S4 final fix wave
  (forward-only picker copy) → Task 6 (decision: yes, the browser family's rows and events too).
- S2 Task 14 (never render Markdown output as HTML) → Task 4 (text nodes; HTML only to the clipboard).
- T30's core half (`unfinalize`, `key_info` and their fakes/tests) already exists from S2; Task 4 and Task 7
  only wire them. The gate assertions for `no_work_signal`/`helper_offline` landed in S4.
- Ruled out here (with reason): Settings § Diagnostics content and the diagnostics bundle → S7 (T13; the section
  anchor exists); audit lines for approve/revoke/rename/hide/unhide/discard/API key/model → S7 Task 1's
  `audit()`, wired at these handlers by S7; the optional Costs "OpenRouter balance" line → eng review 2 NOT in
  scope; hourly rates, budgets, billable ratio, Export PDF, dark theme, Themes & Tray screen, tray popover →
  V2.1 (TODOS.md); e2e WebKitWebDriver smokes → manual checklist (no GUI for agents); the in-memory event buffer
  of Section 2's disk-full row → not built (events write to SQLite; a failed write is logged and capture pauses
  as `disk_full`, S6a).
