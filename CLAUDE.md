# work-lens-linux

## Skill routing

When the user's request matches an available skill, invoke it via the Skill tool. Route only to skills in the session's available-skills list; answer directly for quick questions or small scoped edits.

Key routing rules:
- Product ideas/brainstorming → invoke /office-hours
- Strategy/scope → invoke /plan-ceo-review
- Architecture → invoke /plan-eng-review
- Design system/plan review → invoke /design-consultation or /plan-design-review
- Full review pipeline → invoke /autoplan
- Bugs/errors → invoke /investigate
- QA/testing site behavior → invoke /qa or /qa-only
- Code review/diff check → invoke /review
- Visual polish → invoke /design-review
- Ship/deploy/PR → invoke /ship or /land-and-deploy
- Save progress → invoke /context-save
- Resume context → invoke /context-restore
- Author a backlog-ready spec/issue → invoke /spec

## Prompt/LLM changes

Pattern: `crates/core/src/llm/prompts/**`

Any change under this pattern must run the live eval, which sends three fixture days through the real model and
checks a rubric (no clock times in Client views, every project with 15+ minutes mentioned, yesterday's pending
items addressed):

- Run `WORKLENS_OPENROUTER_KEY=... cargo test -p worklens-core --features live-llm` and attach the output to the PR.
- Review changed snapshots with `cargo insta review`.
- The eval is opt-in and never runs in default CI.
- The eval covers pass 2 only (`prompts/pass2.md`). The fixtures have no frame images, so it never sends pass 1:
  a change to `prompts/pass1.md` also needs a manual recorded-batch check (send a real recorded batch through
  pass 1 and review the timeline) until image fixtures exist. Say in the PR how you checked it.
