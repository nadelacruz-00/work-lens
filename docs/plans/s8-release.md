# Wave S8 — Release pipeline and performance baselines

Spec (binding authority): `/home/nadelacruz/.gstack/projects/work-lens-linux/nadelacruz-unknown-design-20261022-151646.md`.
Spec tasks covered: T16, T18, the `bundle.externalBin` part of T25. Key ranges: Distribution Plan (search "## Distribution
Plan"), Section 9 (search "## Section 9"; smoke tests, P12 fallback), CEO D6 (Linux-only bundles in V2.0), T16 and T18
text (search "**T16", "**T18").

## Global Constraints

- Repository root `/home/nadelacruz/Development/work-lens-linux`, branch `v2/s8-release` (stacked on the latest wave
  branch). Never push, never tag, never create remotes or releases. Workflows are validated with actionlint
  (binary under /tmp/claude-1000/, outside the repo).
- V2.0 release artifacts: AppImage and .deb for x86_64 (`ubuntu-24.04`) and aarch64 (`ubuntu-24.04-arm`), plus the GNOME
  extension zip and the browser extension zip/xpi. No Windows/macOS bundles (CEO D6; TODOS.md).
- Commits: conventional prefix, body ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

### Task 1: Bundle the native host and write `release.yml`

`bundle.externalBin` for `worklens` in `apps/desktop/src-tauri/tauri.conf.json` with a `scripts/prepare-sidecar.sh`
that builds `worklens-cli` for the target and copies it to `src-tauri/binaries/worklens-<target-triple>` before
`tauri build` (gitignore the binaries dir); `.github/workflows/release.yml` on `v*` tags with
`tauri-apps/tauri-action` (2.x) matrix over the two Linux runners, uploading AppImage + .deb to a draft release, plus a
job running `extensions/gnome-shell/pack.sh` and `extensions/browser/pack.sh` and uploading those artifacts; a smoke
job per arch: AppImage `--version` under `xvfb-run`, and the .deb installed in an `ubuntu:24.04` container followed by
`worklens doctor --offline`. Document the P12 `cross` fallback in `docs/ci.md` (extend S1's note). Validate with
actionlint; run `scripts/prepare-sidecar.sh` locally for the host triple and check the copied binary's `--version`.

### Task 2: Performance baselines

`cargo bench` (criterion) in `crates/core/benches/`: dHash on a 1280×800 image and JPEG decode of a 60 %-scaled frame;
`docs/perf.md` with the numbers measured on this aarch64 machine (record CPU model and rustc version) and how to read
the p99 of capture, batch and pass-2 durations from the JSON logs (a `worklens logs stats --days 7` subcommand that
computes p50/p95/p99 per span name from the S7 log files, with a unit test over a fixture log).
