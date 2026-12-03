# Notes for contributors

Working notes for anyone (human or automated) changing WorkLens V2: where things live, the commands that matter, and the traps that have already caught us once. `CLAUDE.md` holds the routing and prompt-change rules; this file holds the engineering traps.

## Layout and commands

See the README for the workspace table and the check commands. In short: build `apps/desktop` first (`npm run build`), run `PROFILE=debug scripts/prepare-sidecar.sh` once (the desktop crate's build script needs `apps/desktop/src-tauri/binaries/worklens-<host-triple>`; without it `--workspace` commands and `tauri dev` fail on a fresh checkout), then `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `npm test` in `apps/desktop`. `worklens doctor` prints the health of the accessibility, screen-recording, keystore, browser-host, ipc-socket and database checks (read-only). User-facing explanations of every notice are in `docs/TROUBLESHOOTING.md`; the state matrix is in `docs/design-states.md`.

## Where data lives

The database and encrypted spill blobs sit under `~/Library/Application Support/WorkLens`; logs are JSON, one file a day, in `~/Library/Logs/WorkLens` (`worklens-YYYY-MM-DD.json`), seven kept. The browser socket is `<data dir>/run/worklens/events.sock` in a 0700 directory. All paths come from `worklens_core::paths`; `WORKLENS_DATA_DIR` and `WORKLENS_RUN_DIR` override them. Tests must never touch the real data directory, the Keychain or a browser profile: they take temp directories and fakes (the null platform, the fake LLM client, a fake clock), and logging tests redirect the log directory to a temp dir.

## Traps that caught us

macOS:

- Focus comes from the Accessibility API, read by a sampler thread every 250 ms (`crates/platform-macos/src/macos`). The window id comes from the private `_AXUIElementGetWindow`; it is the only exact link to the CGWindowID that ScreenCaptureKit uses. Do not replace it with a title match: two windows can share a title.
- Capture goes only through ScreenCaptureKit for the one focused window (`SCScreenshotManager`, macOS 14). Never capture a display.
- The capture checks the focus before and after the screenshot: a different window or title drops the frame. A browser tab switch keeps the window id, so the title check matters. Keep it.
- Without Accessibility there are no focus events (`Link(NotPaired)`); without Screen Recording `capture_focused` answers `AccessDenied`. Never prompt from a background path.
- Permissions and Keychain access are tied to the code signature. An unsigned or re-signed build loses them; tell users to remove the old entry in System Settings and grant again.
- Blur latency decides the browser gate. A focus change reaches the app within one 250 ms sample; the browser extension's blur travels extension, native host, socket and takes tens to hundreds of milliseconds. A rule that trusts "the most recent non-blur event" can therefore authorise a personal window. The gate requires a fresh focus event for the matching title and otherwise waits, then denies. Keep the both-order fake-clock test green.
- Browsers share one bundle id across profiles and window titles collide. Never decide on the title alone.
- `unsafe` code is allowed only in `crates/platform-macos/src/macos`, each block with a `SAFETY` comment. The workspace forbids it everywhere else.
- Without a Mac, `cargo clippy --target aarch64-apple-darwin` still type-checks the native code on Linux if `CC_aarch64_apple_darwin` points at a stub compiler (cc-rs build scripts only need to run, not to produce code). It proves nothing about linking or behaviour.

Privacy, as invariants:

- Fail closed. If masking, the gate, or encryption cannot decide, the frame is skipped or dropped, never stored unmasked or in plain form. Hidden events store no title or URL.
- Never log secrets, frame bytes, tokens, URL query strings or hidden-event titles. Rescue paths log at warn or error with `session_id`, `event_id`, `batch_id`, `app_id` and an error `code`.
- No bare `?` into the UI: a command-boundary error carries a code and is logged.

Language, tooling and tests:

- Tests must not assume a display size, time zone or network. CI runners are small and in UTC; use fixed clocks and temp dirs.
- Perceptual-hash (dHash) tests need images with real edges: it compares horizontal neighbours, so flat fixtures all hash to zero.
- OpenRouter replies are parsed leniently (fenced or wrapped in prose), with one re-ask in JSON mode; indices are clamped to the batch. Keep that when touching `llm/parse.rs`.
- Prompt changes under `crates/core/src/llm/prompts/**` need the live eval described in `CLAUDE.md`.
- Fixtures must be anonymised; never commit real client names (`fixtures/private/` is ignored; the leak guard enforces the denylist).
- Comments explain why, not what. Keep new source comments ASCII, with no em dashes. Copy lives only in `apps/desktop/src/copy.ts` (and the Rust startup and tray mirrors); `apps/desktop/src/troubleshooting.test.ts` requires a `###` heading in `docs/TROUBLESHOOTING.md` for each string in `notices.conditions`, `startup`, `window.quit.title`, `feed.failed.title` and `studio.fallback.title`. A notice in any other copy group is not checked: add the group to that test when you add one.

## State machines

The ASCII diagrams for SESSION, FRAME, BATCH and the browser GATE sit at the top of the modules that implement them: `crates/core/src/session/mod.rs`, `crates/core/src/capture/frames.rs` and `crates/core/src/events/gate.rs`. The focus tracker's rules are at the top of `crates/platform-macos/src/tracker.rs`. Update the diagram with any change to the transitions.
