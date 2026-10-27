# Wave S7 — Observability, `worklens doctor` and contributor docs

Spec (binding authority): `/home/nadelacruz/.gstack/projects/work-lens-linux/nadelacruz-unknown-design-20261022-151646.md`.
Spec tasks covered: T13, T17. Key ranges: Observability (312-323), Section 8 (search "## Section 8"), audit lines T11
(309-310), Section 2 USER SEES column (1379-1409), design review notice primitives and state matrix (search "### Notice
primitives" and "### State matrix"), T17 text (search "**T17").

## Global Constraints

- Repository root `/home/nadelacruz/Development/work-lens-linux`, branch `v2/s7-observability` (stacked on the latest
  wave branch). Never push, never create remotes, never touch other branches.
- Checks per task: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (build the frontend first: `npm run build` in apps/desktop; WebKitGTK headers are installed on this machine); where the
  desktop frontend is touched, `npm test` and `npm run build` in `apps/desktop`.
- Logs: `tracing` JSON, `~/.local/share/worklens/logs/worklens-YYYY-MM-DD.json`, daily rotation, keep 7; every rescue
  logs at warn/error with `session_id`, `event_id`, `batch_id`, `app_id` and an error `code`; never secrets, frame bytes,
  hidden-event titles, tokens, URL query strings. Tests redirect the log dir to a temp dir.
- Commits: conventional prefix, body ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

### Task 1: Structured logging, counters and audit lines

`core::telemetry`: `init_logging(dir, keep_days = 7) -> guard` (tracing-subscriber JSON + `tracing-appender` daily
rolling; prune files older than 7 days at init); `Counters` (atomics) for frames captured/skipped/deduped/spilled/
purged, batches ok/failed/permanent, gate allowed/denied/timeout, reconnects, keystore pauses, with a serialisable
snapshot; `LastErrors` ring buffer of 20 `{ts, code, message}`; `audit(event: AuditEvent)` writing one structured line
per approve/revoke profile, hide/unhide app, discard frames, change API key, change model (no secret values). Wire the
counters into the S4 policy/frames/gate code paths where they already return outcomes (no behaviour change). Tests:
JSON line shape; redaction (a `Secret`, a token-like 64-hex string passed as a field named `token`, and a URL with a
query string never appear); prune keeps 7 files; ring buffer keeps the newest 20; each audit kind writes one line.

### Task 2: `worklens doctor` and the diagnostics bundle

`worklens doctor [--offline]` checks: extension on the session bus + interface version, pair file mode 0600, keystore
reachable (skipped with `--offline`), browser host manifests + host version, IPC socket state, DB schema version vs
`SCHEMA_VERSION`; prints one line per check `ok|warn|fail <name>: <detail>` and exits 0 when no `fail`.
`core::diagnostics::bundle(out_zip, sources)` zips the last 7 log files, settings without secrets, versions (app,
extension interface, schema) and the doctor output (`zip` crate). Tests: each check against fakes/temp dirs (no real
bus: the D-Bus check uses the S3 fake-bus harness or is abstracted behind a trait); `--offline` skips network/keystore;
the bundle contains exactly the expected entries and no file containing the canary secret.

### Task 3: Troubleshooting and contributor docs

`docs/TROUBLESHOOTING.md`: one entry per user-visible notice from the design's notice primitives / Section 2 USER SEES
column (title = the exact copy, then cause, what WorkLens already did, what the user can do, which `worklens doctor`
line confirms it). `AGENTS.md`: V1's "traps that caught us" (port from `.superpowers/v1-reference/AGENTS.md`, keeping only
what still applies) plus the Wayland traps from the spec (no Introspect, portal drops on lock, capture only through the
extension, blur latency, extension reload needs logout on Wayland). ASCII state-machine comments (SESSION, FRAME, BATCH,
PAIRING, GATE from spec 1250-1275) at the top of the S4/S3 modules that implement them. README "Privacy" section
(what is captured, what never leaves the machine, hidden/personal handling, the pair-file residual risk from spec
386-389). A test (or `cargo test` doc check) asserts every notice copy string used in code appears as a heading in
TROUBLESHOOTING.md.
