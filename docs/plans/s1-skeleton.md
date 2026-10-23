# Wave S1 — Workspace skeleton and CI

Spec (binding authority): `/home/nadelacruz/.gstack/projects/work-lens-linux/nadelacruz-unknown-design-20261022-151646.md`
(the approved WorkLens V2 design doc with CEO, engineering and design reviews; read only the sections a task names).
Spec tasks covered: T1 (skeleton + ci.yml), T25 (build frontend before `cargo test --workspace`), the `denylist-hash`
helper the D10 leak guard needs, and the T26 probe-doc placeholders. The `bundle.externalBin` part of T25 moves to wave
S5 (the browser host does not exist yet).

## Global Constraints

- Repository root: `/home/nadelacruz/Development/work-lens-linux` (GitHub name will be `nadelacruz-00/work-lens`). Work on
  the current branch `v2/s1-skeleton`. Never push, never create remotes, never touch `main`.
- Workspace layout is fixed by the spec (section "Workspace layout", eng review D1): `crates/core`, `crates/cli`
  (binary `worklens`), `crates/platform` (trait + `null` module), `crates/platform-linux-gnome` (whole crate
  `#![cfg(target_os = "linux")]`), `apps/desktop` (Tauri 2 + React/TS/Tailwind), `extensions/`, `docs/`, `fixtures/`.
- Rust: edition 2024, `rust-version = "1.90"` (Tauri 2.12 crates require 1.90). `core` denies `clippy::unwrap_used` and `clippy::expect_used`
  (`clippy.toml` allows them inside `#[test]`). Every task ends with these three commands clean:
  `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- Local toolchain: prefix commands with `export PATH=$HOME/.cargo/bin:$PATH`. npm is not installed system-wide; use
  `COREPACK_ENABLE_DOWNLOAD_PROMPT=0 corepack npm@10.9.2 <args>` (define a shell function `npm` for convenience).
- This machine has no WebKitGTK development headers and no `pkg-config` (no sudo). The `apps/desktop/src-tauri` crate is
  a workspace member but NOT a default member, so plain `cargo test` / `cargo clippy` skip it; it is compiled in CI
  only. Do not try to install system packages.
- Pinned versions already chosen (do not change without reason): tauri 2.12.5, tauri-build 2.7.4, @tauri-apps/api
  2.12.4, @tauri-apps/cli 2.12.4, react/react-dom 19.3.1, vite 8.3.5, @vitejs/plugin-react 6.1.2, typescript 7.0.2,
  tailwindcss + @tailwindcss/vite 4.3.3, vitest 5.0.5, jsdom 29.1.1, @testing-library/react 16.3.3,
  @testing-library/jest-dom 7.0.1. Stay on Tauri 2.x (3.0 is alpha).
- TDD for every behaviour: write the failing test, run it and see it fail for the right reason, then the minimal code.
  Configuration files, generated assets and workflow YAML are exempt but must be validated as stated per task.
- No network access in tests. No real client names, hosts or people anywhere in the repo (spec D10).
- Commits: conventional prefix (`feat:`, `chore:`, `ci:`, `docs:`, `test:`), imperative subject, and the body ends with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Never commit `.claude/`, `node_modules/`, `target/`,
  `apps/desktop/dist/` or anything under `fixtures/private/` except `.gitkeep`.

### Task 1: Complete the workspace skeleton and the desktop app scaffold

**Context.** Part of the skeleton already exists in the working tree, uncommitted, written test-first by the controller
before this plan existed. Review it, keep what is right, and commit it as part of this task:
- `Cargo.toml` (workspace, `default-members` excludes the Tauri crate), `clippy.toml`, `rust-toolchain.toml`, `Cargo.lock`.
- `crates/platform`: `Capabilities { focus, capture, picker }` and `null::NullPlatform::capabilities()` (all false), with a unit test.
- `crates/cli`: clap-based `worklens` binary; `tests/version.rs` covers `--version` and exit code 2 on an unknown command.
- `crates/core/src/leak.rs`: hashed denylist (`sha256:<hex>` lines of normalised phrases), `normalise`, `entry_for`,
  `Denylist::parse`, `Denylist::scan` (word n-grams up to 4 words plus parent domains), 10 unit tests;
  `crates/core/tests/fixtures_denylist.rs` (canary self-check + scan of `fixtures/`); `fixtures/denylist.txt` (canary only).
- `crates/platform-linux-gnome`: empty `#![cfg(target_os = "linux")]` crate.
- `apps/desktop`: `package.json` (+ `package-lock.json`), `index.html`, `vite.config.ts`, `tsconfig.json`,
  `src/main.tsx`, `src/App.tsx`, `src/App.test.tsx` (heading renders "WorkLens"), `src/test-setup.ts`,
  `src/styles/theme.css` (`@import "tailwindcss";`), `src-tauri/Cargo.toml`, `src-tauri/src/{lib.rs,main.rs}` stubs.

**Known breakage to fix:** `npm run build` (which runs `tsc --noEmit && vite build`) fails with
`TS2882 ... side-effect import of './styles/theme.css'` and `'test' does not exist in type 'UserConfigExport'` in
`vite.config.ts`. Fix by adding `src/vite-env.d.ts` (`/// <reference types="vite/client" />`) and importing
`defineConfig` from `vitest/config` in `vite.config.ts`.

**Build:**
1. `worklens denylist-hash <PHRASE>...` subcommand (TDD, integration test in `crates/cli/tests/`): joins the arguments
   with single spaces and prints exactly `core::leak::entry_for(phrase)` followed by `\n`, exit 0. With no phrase it is a
   usage error (exit 2). Tests: output for `denylist-hash "Acme Corp"` equals the `entry_for("Acme Corp")` line;
   `denylist-hash Acme Corp` (two args) prints the same line; no args → exit code 2.
2. Tauri crate (`apps/desktop/src-tauri`):
   - `build.rs` calling `tauri_build::build()`.
   - `src/lib.rs`: `pub fn run()` that builds `tauri::Builder::default()` and runs `tauri::generate_context!()`;
     `src/main.rs` calls `worklens_desktop_lib::run()`.
   - `tauri.conf.json` (schema `https://schema.tauri.app/config/2`): `productName` "WorkLens", `version` "0.1.0",
     `identifier` "com.nadelacruz.worklens" (this exact app id is excluded from capture elsewhere in the spec);
     `build`: `frontendDist` "../dist", `devUrl` "http://localhost:1420", `beforeDevCommand` "npm run dev",
     `beforeBuildCommand` "npm run build"; one window: `label` "main", `title` "WorkLens", `width` 1440,
     `height` 900, `minWidth` 1024, `minHeight` 700, `decorations` true (custom chrome lands in wave S6a);
     a restrictive CSP: `default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; connect-src ipc: http://ipc.localhost`;
     `bundle`: `active` true, `targets` ["appimage", "deb"], `icon` listing the generated files.
   - `capabilities/default.json` granting the `main` window `core:default` only.
   - Icons in `src-tauri/icons/`: `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.png` (512×512) and `icon.ico`
     (Windows CI compiles the crate and `tauri-build` embeds `icon.ico`). Generate them with a small, committed,
     stdlib-only Python script `tools/icons/make_icons.py` (zlib + struct, no Pillow): an outlined circle ("lens") in
     accent `#eb6200` on a transparent background, ring width ~1/10 of the size; the `.ico` may embed PNG data.
     Running the script twice must produce byte-identical files.
3. `README.md` at the root: one paragraph on what WorkLens V2 is, the workspace layout, and how to run the checks locally
   (Rust via rustup, npm via corepack, the Tauri crate compiling in CI only until WebKitGTK headers are installed; give the
   apt package list: `build-essential pkg-config file libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev libgtk-3-dev libssl-dev librsvg2-dev libxdo-dev`).
4. `docs/probes/gnome-capture.md`: a results template whose first line is `dialogs=pending frames=pending leaks=pending`
   (filled by the S3 probe, spec T6) followed by `tauri_dev=pending` and `browser_focus_latency_ms=pending`
   (spec T26; these are manual checks on this machine) and one short paragraph per field saying how it will be measured.

**Verify:** the three Rust commands from Global Constraints; in `apps/desktop`: `npm test` (1 passing) and
`npm run build` (succeeds, writes `dist/`); `python3 tools/icons/make_icons.py` twice then `git status --short` shows no
icon changes after the second run; `cargo metadata --format-version 1 >/dev/null` succeeds (proves the Tauri manifest
parses). Do not run `cargo build -p worklens-desktop` locally (no WebKitGTK headers; CI covers it).

### Task 2: CI workflow, dependency updates and the arm fallback note

Spec: section "Distribution Plan" / Section 9 (`ci.yml` on four runners; `cargo audit`; `npm audit --audit-level=high`;
`Cargo.lock` and `package-lock.json` committed; Dependabot on; P12 arm-runner fallback), eng-review late evidence
(T25: `npm ci && npm run build` before `cargo test --workspace` on every runner).

**Build `.github/workflows/ci.yml`:**
- Triggers: `pull_request`, and `push` to `main`. `concurrency` group per ref with `cancel-in-progress: true`.
  `permissions: contents: read`.
- Job `test` with `strategy.fail-fast: false` and `matrix.os: [ubuntu-24.04, ubuntu-24.04-arm, windows-latest, macos-latest]`:
  1. `actions/checkout@v4`.
  2. Linux only (`if: runner.os == 'Linux'`): `sudo apt-get update` then install exactly
     `build-essential pkg-config file libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev libgtk-3-dev libssl-dev librsvg2-dev libxdo-dev`.
  3. `actions/setup-node@v4` with `node-version: 24`, `cache: npm`, `cache-dependency-path: apps/desktop/package-lock.json`.
  4. `dtolnay/rust-toolchain@stable` with `components: clippy, rustfmt`; `Swatinem/rust-cache@v2`.
  5. In `apps/desktop`: `npm ci`, `npm run build`, `npm test`.
  6. `cargo fmt --all -- --check` (Linux x86_64 only is enough: `if: matrix.os == 'ubuntu-24.04'`).
  7. `cargo clippy --workspace --all-targets -- -D warnings`.
  8. `cargo test --workspace` (this includes the fixtures denylist test in `crates/core/tests/`).
- Job `audit` on `ubuntu-24.04`: `cargo audit` (install with `taiki-e/install-action@v2`, `tool: cargo-audit`) and, in
  `apps/desktop`, `npm ci` then `npm audit --audit-level=high`.
- Every `run:` step that needs bash on Windows sets `shell: bash`.

**Build `.github/dependabot.yml`:** version 2; ecosystems `cargo` (directory `/`), `npm` (directory `/apps/desktop`),
`github-actions` (directory `/`); weekly schedule; group minor+patch updates per ecosystem.

**Build `docs/ci.md`:** what each CI job checks and why (one line each), how to reproduce locally, and the P12 fallback:
if `ubuntu-24.04-arm` is unavailable, build and test aarch64 with `cross` on x86_64 (give the command), which is the
documented second path; the arm runner's availability is verified by the first CI run.

**Verify:** the workflow YAML is valid and lint-clean. Download the `actionlint` release binary for linux arm64 into a
temp directory outside the repo and run it on `.github/workflows/ci.yml` (no findings). If the download is impossible,
parse both YAML files with Node (`npx --yes yaml@2 valid < file` or an equivalent one-liner) and say so in the report.
The three Rust commands from Global Constraints still pass.
