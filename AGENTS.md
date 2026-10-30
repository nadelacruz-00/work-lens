# Notes for contributors

Working notes for anyone (human or automated) changing WorkLens V2: where things live, the commands that matter, and the traps that have already caught us once. `CLAUDE.md` holds the routing and prompt-change rules; this file holds the engineering traps.

## Layout and commands

See the README for the workspace table and the check commands. In short: build `apps/desktop` first (`npm run build`), run `PROFILE=debug scripts/prepare-sidecar.sh` once (the desktop crate's build script needs `apps/desktop/src-tauri/binaries/worklens-<host-triple>`; without it `--workspace` commands and `tauri dev` fail on a fresh checkout), then `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `npm test` in `apps/desktop`. `worklens doctor` prints the health of the extension, pair-file, keystore, browser-host, ipc-socket and database checks (read-only). User-facing explanations of every notice are in `docs/TROUBLESHOOTING.md`; the state matrix is in `docs/design-states.md`.

## Where data lives

The database, encrypted spill blobs and logs sit under `~/.local/share/worklens`; logs are JSON, one file a day (`logs/worklens-YYYY-MM-DD.json`), seven kept. The pairing token lives in a 0600 pair file in a 0700 directory. Tests must never touch the real data directory, keyring, session bus or a browser profile: they take temp directories and fakes (the null platform, the fake LLM client, a fake clock), and logging tests redirect the log directory to a temp dir.

## Traps that caught us

Wayland and GNOME:

- There is no `org.gnome.Shell.Introspect` on GNOME Wayland, so no process can ask which window has focus. Focus and window identity come only from the WorkLens GNOME extension over D-Bus. Do not add a second source "just in case".
- Capture goes only through the extension. No portal screenshot or screen-cast code path is a substitute.
- The screen-cast portal drops its session when the screen locks, and restore tokens are single-use. Never design a flow that assumes a stream survives lock or sleep.
- Extension code reloads only at login on Wayland. After editing `extensions/gnome-shell`, you must log out and back in; disabling and enabling it does not load new files. Tell users the same.
- Blur latency decides the browser gate. A focus event takes milliseconds over D-Bus; the extension's blur travels extension, native host, socket and takes tens to hundreds of milliseconds. A rule that trusts "the most recent non-blur event" can therefore authorise a personal window. The gate requires a fresh focus event for the matching title and otherwise waits, then denies. Keep the both-order fake-clock test green.
- Browsers share one app id across profiles and window titles collide. Never decide on the title alone.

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

The ASCII diagrams for SESSION, FRAME, BATCH, PAIRING and the browser GATE sit at the top of the modules that implement them: `crates/core/src/session/mod.rs`, `crates/core/src/capture/frames.rs`, `crates/platform-linux-gnome/src/client.rs` and `crates/core/src/events/gate.rs`. Update the diagram with any change to the transitions.
