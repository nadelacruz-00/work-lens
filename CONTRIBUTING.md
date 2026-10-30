# Contributing

Before opening a PR run `PROFILE=debug scripts/prepare-sidecar.sh` once (the desktop crate needs the CLI sidecar to build), then `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`
and `cargo test --workspace`.

## Prompt changes

Changes under `crates/core/src/llm/prompts/**` need the live eval, because recorded tests cannot show how a real
model reacts to new wording.

1. Run `WORKLENS_OPENROUTER_KEY=<key> cargo test -p worklens-core --features live-llm`. It runs day-a, day-b and
   day-c through the real model (`WORKLENS_EVAL_MODEL`, default `google/gemini-2.5-flash`) and fails on any rubric
   miss: clock times in a Client render, a project with 15+ minutes not mentioned, or day-c ignoring yesterday's
   pending items. Without the key the test prints a skip message and passes.
2. Attach the output to the PR.
3. Review changed snapshots with `cargo insta review`.

The eval costs real money and needs network, so it never runs in default CI.

The eval covers pass 2 only (`prompts/pass2.md`). The fixture days have no frame images, so it never sends pass 1.
Until image fixtures exist, a change to `prompts/pass1.md` also needs a manual recorded-batch check: send a real
recorded batch through pass 1 with the new prompt, review the resulting timeline, and say in the PR how you checked
it.

To try a day by hand: `worklens eod --fixture fixtures/days/day-a.json --recorded fixtures/days/day-a.pass2.json`,
or `--live --model <id>` with `WORKLENS_OPENROUTER_KEY` set.
