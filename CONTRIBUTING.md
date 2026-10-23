# Contributing

Before opening a PR run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`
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

To try a day by hand: `worklens eod --fixture fixtures/days/day-a.json --recorded fixtures/days/day-a.pass2.json`,
or `--live --model <id>` with `WORKLENS_OPENROUTER_KEY` set.
