# CI

Workflow: `.github/workflows/ci.yml`. Dependency updates: `.github/dependabot.yml` (weekly, minor and patch grouped per ecosystem).

## Jobs

- `test` (ubuntu-24.04, ubuntu-24.04-arm, windows-latest, macos-latest): builds the frontend, then formats, lints and tests the whole workspace on every platform, so the Tauri crate and the platform crates compile everywhere.
  - `npm ci`, `npm run build`, `npm test` in `apps/desktop`: the Tauri crate needs `apps/desktop/dist` at compile time, so the frontend must be built before any cargo command.
  - `cargo fmt --all -- --check` (ubuntu-24.04 only): formatting is platform independent.
  - `cargo clippy --workspace --all-targets -- -D warnings`: no warnings anywhere, including the Tauri crate (it is not a default member, hence `--workspace`).
  - `cargo test --workspace`: unit and integration tests, including the fixtures denylist leak guard in `crates/core/tests/`.
- `audit` (ubuntu-24.04): `cargo audit` for known Rust advisories and `npm audit --audit-level=high` for high or critical npm advisories.

## Reproduce locally

```sh
cd apps/desktop && npm ci && npm run build && npm test && cd ../..
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo audit && (cd apps/desktop && npm audit --audit-level=high)
```

On Linux the Tauri crate needs the system packages listed in the workflow (`libwebkit2gtk-4.1-dev` and friends). Without them, drop `--workspace` to skip the Tauri crate.

## P12: arm runner fallback

The `ubuntu-24.04-arm` runner's availability is verified by the first CI run. If it is unavailable, build and test aarch64 with `cross` on x86_64. This is the documented second path:

```sh
cargo install cross --locked
cross test --workspace --exclude worklens-desktop --target aarch64-unknown-linux-gnu
```

The Tauri crate is excluded because `cross` images do not ship the WebKitGTK arm64 development packages.

### Release builds on the fallback path

`release.yml` builds aarch64 bundles natively on `ubuntu-24.04-arm`. If that runner is unavailable, the aarch64 bundle job cannot be cross-built with `cross`, for the same WebKitGTK reason. The fallback is then:

Current choice: with the arm runner unavailable, a tag ships the x86_64 AppImage and .deb plus a bare aarch64 CLI only; there is no aarch64 .deb or AppImage.

- Ship x86_64 only for that tag: the aarch64 `bundle` job fails without blocking the x86_64 one (`fail-fast: false`), and `smoke` runs regardless (`if: !cancelled()`), so the x86_64 smoke still runs and only the aarch64 smoke leg fails, at its artifact download.
- Build the aarch64 `worklens` sidecar alone with `cross build --release -p worklens-cli --target aarch64-unknown-linux-gnu`, which needs no WebKitGTK, and attach it to the draft release by hand until the arm runner is back.

## Release

Workflow: `.github/workflows/release.yml`, triggered by a `v*` tag. It never publishes: the release stays a draft.

- `draft`: fails unless the tag (without the `v`) equals the workspace Cargo version (and `tauri.conf.json`'s `version`, if one is set), then creates the draft release once so the matrix builds do not race. On a re-run of the whole workflow it reuses the existing draft for the tag.
- `bundle` (x86_64 on `ubuntu-24.04`, aarch64 on `ubuntu-24.04-arm`): `scripts/prepare-sidecar.sh` builds `worklens-cli` and copies it to `apps/desktop/src-tauri/binaries/worklens-<target-triple>`; `tauri-apps/tauri-action` then bundles the AppImage and .deb (Tauri installs the sidecar as plain `worklens` beside the app binary, which `helper.rs::cli_path()` resolves) and uploads them to the draft.
- `extensions`: runs `extensions/gnome-shell/pack.sh` and `extensions/browser/pack.sh` and uploads the GNOME zip, the Chromium zip and the Firefox xpi.
- `smoke` (per arch): extracts the AppImage, runs the bundled `worklens --version` and starts the app under `xvfb-run`; installs the .deb in an `ubuntu:24.04` container and runs `worklens doctor --offline`.

Tauri's build script requires `binaries/worklens-<host-triple>` to exist, so run `scripts/prepare-sidecar.sh` once before any local `cargo clippy --workspace` or `cargo test --workspace` (CI does this in the `test` job, with `PROFILE=debug`; `release.yml` builds the release profile). Note that `tauri-build` copies the sidecar to `target/<profile>/worklens`, overwriting the CLI binary cargo built there; re-run `scripts/prepare-sidecar.sh` after changing the CLI, before running the CLI tests locally, or they exercise a stale binary. `scripts/test-sidecar-config.sh` checks the `externalBin` wiring and triple detection.

Actions in `release.yml` are pinned to exact versions (`dtolnay/rust-toolchain` by commit, as it publishes no exact tags). `tauri-apps/tauri-action` is on `action-v1.0.0`, the current release.

## Prompt snapshots

`.github/workflows/prompts.yml` runs on pull requests touching `crates/core/src/llm/prompts/**`, `crates/core/src/eod/pass2.rs` (which embeds `prompts/pass2.md`) or their snapshots: `cargo test -p worklens-core --lib -- llm:: eod::pass2::` with `INSTA_UPDATE=no`, so an unreviewed snapshot change fails for both the llm and the pass-2 snapshots. It never enables `live-llm`; the live eval stays opt-in per CLAUDE.md.
