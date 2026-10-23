# WorkLens V2

WorkLens V2 is a Tauri 2 + Rust + React desktop app that turns focused-window screenshots into a client-ready end-of-day report. It captures only the window you are working in, keeps everything on your machine, and helps you assemble a report you can hand to a client.

## Workspace layout

| Path | Purpose |
| --- | --- |
| `crates/core` | Pure Rust domain logic (no OS calls), including the fixtures leak guard |
| `crates/cli` | The `worklens` command-line binary |
| `crates/platform` | Platform trait and a `null` implementation |
| `crates/platform-linux-gnome` | Linux/GNOME platform implementation (`cfg(target_os = "linux")`) |
| `apps/desktop` | Tauri 2 app: React + TypeScript + Tailwind frontend, `src-tauri` Rust shell |
| `extensions/` | Browser extensions (added in later waves) |
| `docs/` | Documentation and probe results |
| `fixtures/` | Committed, anonymised test fixtures (`fixtures/private/` is never committed) |
| `tools/` | Developer scripts (e.g. `tools/icons/make_icons.py`) |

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
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

These run on the default workspace members. The Tauri crate (`apps/desktop/src-tauri`) is not a default member: it links WebKitGTK, so it compiles in CI only until the headers are installed locally. To build it, install:

```sh
sudo apt install build-essential pkg-config file libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev libgtk-3-dev libssl-dev librsvg2-dev libxdo-dev
```

and run `cargo test --workspace` (after the frontend build above).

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
