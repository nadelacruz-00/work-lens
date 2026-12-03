# WorkLens V2

WorkLens V2 is a Tauri 2 + Rust + React desktop app that turns focused-window screenshots into a client-ready end-of-day report. It captures only the window you are working in, keeps everything on your machine, and helps you assemble a report you can hand to a client.

## Workspace layout

| Path | Purpose |
| --- | --- |
| `crates/core` | Pure Rust domain logic (no OS calls), including the fixtures leak guard |
| `crates/cli` | The `worklens` command-line binary |
| `crates/platform` | Platform trait and a `null` implementation |
| `crates/platform-macos` | macOS backend: focus (Accessibility), capture (ScreenCaptureKit), session signals, Keychain. The only crate with `unsafe` code (in `src/macos`) |
| `apps/desktop` | Tauri 2 app: React + TypeScript + Tailwind frontend, `src-tauri` Rust shell |
| `extensions/browser` | The browser extension (Firefox and Chromium families) |
| `docs/` | Documentation and probe results |
| `fixtures/` | Committed, anonymised test fixtures (`fixtures/private/` is never committed) |
| `tools/` | Developer scripts (e.g. `tools/icons/make_icons.py`) |

## Privacy

What WorkLens records: while a session is running, the focused window's application, title and time, and a screenshot of that window only (never the whole screen) every so often. Browser tabs are recorded only for a browser profile you have named and approved as your work profile.

What stays on your machine: events, frames, reports and settings live in a local database and encrypted files under `~/Library/Application Support/WorkLens`. Waiting frames are encrypted with a key held in the login Keychain; if the Keychain is locked, capture pauses rather than writing them in plain form. The only network call is to OpenRouter, to summarise batches of frames with your own API key; frames are deleted after a successful upload and spilled frames are purged after 24 hours. No telemetry is sent, and logs hold ids, counts and error codes, never frame contents, tokens or titles of hidden windows.

Hidden and personal handling: apps you hide, WorkLens itself, and any browser window that is not provably in an approved work profile are stored as hidden rows with no title or URL and are never captured. Hiding a browser hides every browser row of that browser family, and its events are dropped from then on. The extension in a profile sends nothing to the app until you name the profile and mark it as your work profile, and the app also needs your approval, so personal and unnamed profiles are never read. If the browser helper is offline, browser windows stay hidden.

Permissions: WorkLens needs Accessibility (to read which app and window have focus) and Screen Recording (to capture that window). Both are granted in System Settings → Privacy & Security. Without them nothing is recorded or captured.

Residual risk: the browser helper talks to the app over a Unix socket in a 0700 directory under the WorkLens data directory. The app stores only a hash of each browser profile's token. Any process running as your user can reach the socket, as it could read your other private files, so this does not protect against malware running as you.

See `docs/TROUBLESHOOTING.md` for what each notice means and `worklens doctor` for a health check.

## Running WorkLens locally

WorkLens runs on macOS 14 or later, on Apple silicon. One command builds and starts everything (the frontend, the CLI sidecar, the browser helper and browser extension, a `worklens doctor` health check, then the Vite dev server and the desktop app):

```sh
scripts/dev-up.sh            # options: --no-browser --skip-build --open-browser
```

It changes your real Mac: it writes the browser helper to `~/Library/Application Support/WorkLens/bin` with native-messaging manifests, and runs the app against your login Keychain. Browsers don't let scripts load extensions, so it prints the steps for that. Ctrl+C stops the app and the dev server.

- Use rustup's toolchain (Rust 1.95 or later) and the Xcode command line tools (`xcode-select --install`).
- macOS ties the Accessibility and Screen Recording permissions, and Keychain access, to the code signature. An unsigned dev build is a new app after each rebuild: expect to grant the permissions again (remove the old WorkLens entry first) and to answer Keychain prompts.
- `WORKLENS_DATA_DIR` and `WORKLENS_RUN_DIR` move the data and socket directories (tests use them). Do not set them for a normal run.

## Checking a build on a Mac

`scripts/macos-e2e.sh` builds an ad-hoc signed app (no Apple account), runs every test, and runs the automated part of `docs/probes/macos-manual.md`. CI has no macOS runners: run it on your own Mac.

## Running the checks locally

Build the frontend first, because the Tauri crate embeds `apps/desktop/dist`:

```sh
cd apps/desktop
corepack npm@10.9.2 ci
corepack npm@10.9.2 run build
corepack npm@10.9.2 test
cd ../..
```

Rust, via [rustup](https://rustup.rs) (`rust-toolchain.toml` tracks the stable channel):

```sh
PROFILE=debug scripts/prepare-sidecar.sh   # once: the desktop crate's build needs the CLI sidecar
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The sidecar step is also needed before `cargo clippy --workspace`, `cargo test --workspace` and `tauri dev`; re-run it after changing the CLI.

`cargo test --workspace` also builds the Tauri crate (after the frontend build above and `PROFILE=debug scripts/prepare-sidecar.sh`). The native code in `crates/platform-macos/src/macos` builds only on macOS; elsewhere the crate falls back to the null platform, so the rest of the workspace still builds and tests on Linux.

To add a name to the fixtures denylist without committing it in clear text, run:

```sh
cargo run -p worklens-cli -- denylist-hash "Client Name"
```

and append the printed line to `fixtures/denylist.txt`. Phrases may have at most 4 words; add several shorter entries for longer names. Digests deter casual reading but a guessed name can still be confirmed by hashing it.

## Exporting V1 days

Tests run against "fixture days": JSON files describing one day of sessions, frames, tasks and events. Real days come from the V1 (Windows) database, so raw exports never leave `fixtures/private/` (gitignored); only anonymised copies are committed to `fixtures/days/`.

1. Copy V1's database to this machine. V1 keeps it at `%APPDATA%\WorkLens\worklens.db` (the Roaming application-data folder, `AppPaths.cs`). Close V1 first so the copy is consistent.
2. Find the session ids of the day you want (they are the `id` column of the `sessions` table; all sessions must start on the same local day).
3. Run `import-v1` twice, once raw and once anonymised:

```sh
cargo run -p worklens-cli -- import-v1 --db worklens.db --session 12 --session 13 --out fixtures/private/2026-03-02.json
cargo run -p worklens-cli -- import-v1 --db worklens.db --session 12 --session 13 --out fixtures/days/2026-03-02.json --anonymise --seed 1
```

Without `--anonymise` the output file must sit directly inside a `fixtures/private/` directory (checked on its real path, so an ancestor such as macOS `/private/var` does not count); otherwise the command exits with status 2. The anonymiser replaces titles, window titles, details, overviews and project names with the same number of fake words, app names with `app-<word>`, and URLs with `https://<word>.example/` plus fake path segments. Timestamps, counts, costs and order are unchanged, and categories outside the standard list become `Other`. The same seed gives the same output.

Before committing an anonymised day, add the real client and project names to the denylist so the leak guard catches anything the anonymiser missed. Add entries with spaces: `worklens denylist-hash "acme corp"` matches both "Acme Corp" and `acme-corp`, but an entry written with a joiner (`acme-corp`) does not match the spaced form "Acme Corp".

## Before you push

`tools/pre-push.sh` runs the leak-guard test and the format check. Install it as a git hook (optional, not installed automatically):

```sh
ln -s ../../tools/pre-push.sh .git/hooks/pre-push
```

Or just run `tools/pre-push.sh` by hand before pushing.
