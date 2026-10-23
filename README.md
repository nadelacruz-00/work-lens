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

## Before you push

`tools/pre-push.sh` runs the leak-guard test and the format check. Install it as a git hook (optional, not installed automatically):

```sh
ln -s ../../tools/pre-push.sh .git/hooks/pre-push
```

Or just run `tools/pre-push.sh` by hand before pushing.
