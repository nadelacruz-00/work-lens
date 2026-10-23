//! Opt-in live eval: three fixture days through the real model against a rubric.
//!
//! Run with `WORKLENS_OPENROUTER_KEY=... cargo test -p worklens-core --features live-llm`.
//! `WORKLENS_EVAL_MODEL` overrides the model (default `google/gemini-2.5-flash`).
//! Required for any change under `crates/core/src/llm/prompts/**`; never run in default CI.

#![cfg(feature = "live-llm")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use regex::Regex;
use std::path::{Path, PathBuf};
use worklens_core::eod::model::EodDraft;
use worklens_core::eod::pass2::{Pass2Input, run_pass2};
use worklens_core::eod::render::{ClientGroup, Format, render_client};
use worklens_core::fixtures::FixtureDay;
use worklens_core::llm::OpenRouterClient;
use worklens_core::secret::Secret;

const DEFAULT_MODEL: &str = "google/gemini-2.5-flash";
const MIN_MENTION_MINUTES: i64 = 15;

fn days_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/days")
}

fn load_input(name: &str) -> Pass2Input {
    let day: FixtureDay = serde_json::from_str(
        &std::fs::read_to_string(days_dir().join(format!("{name}.json"))).unwrap(),
    )
    .unwrap();
    Pass2Input::from_fixture(&day).unwrap()
}

fn all_items(draft: &EodDraft) -> impl Iterator<Item = &worklens_core::eod::model::EodItem> {
    draft
        .done
        .iter()
        .chain(&draft.in_progress)
        .chain(&draft.up_next)
}

/// Words of 5+ letters, lowercased.
fn long_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphabetic())
        .filter(|w| w.chars().count() >= 5)
        .map(str::to_lowercase)
        .collect()
}

/// The "In progress" and "Up next" parts of a yesterday reference.
fn pending_part(yesterday_ref: &str) -> String {
    yesterday_ref
        .split(';')
        .map(str::trim)
        .filter(|p| {
            let l = p.to_lowercase();
            l.starts_with("in progress") || l.starts_with("up next")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[tokio::test]
async fn real_model_meets_rubric() {
    let Ok(key) = std::env::var("WORKLENS_OPENROUTER_KEY") else {
        eprintln!("SKIPPED live-llm eval: set WORKLENS_OPENROUTER_KEY to run it");
        return;
    };
    let model = std::env::var("WORKLENS_EVAL_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.into());
    let client = OpenRouterClient::with_default_base(Secret::new(key)).unwrap();
    let clock = Regex::new(r"\d{1,2}:\d{2}").unwrap();

    let mut failures = Vec::new();
    for name in ["day-a", "day-b", "day-c"] {
        let input = load_input(name);
        let (draft, _) = run_pass2(&client, &input, &model, &[])
            .await
            .unwrap_or_else(|e| panic!("{name}: model call failed: {e}"))
            .unwrap_or_else(|| panic!("{name}: fixture has nothing to report"));

        // (1) no clock times in any Client render.
        for group in [ClientGroup::ByStatus, ClientGroup::ByProject] {
            for format in [Format::Markdown, Format::Html, Format::Text] {
                let out = render_client(&draft, &input.projects, group, format);
                if let Some(m) = clock.find(&out) {
                    failures.push(format!(
                        "{name}: clock time {:?} in Client render",
                        m.as_str()
                    ));
                }
            }
        }

        // (2) every project with enough work time is mentioned in at least one item.
        for s in &input.project_summaries {
            let Some(id) = s.project_id else { continue };
            if s.minutes >= MIN_MENTION_MINUTES
                && !all_items(&draft).any(|i| i.project_id == Some(id))
            {
                failures.push(format!(
                    "{name}: project {id} ({} min) not mentioned",
                    s.minutes
                ));
            }
        }

        // (3) day-c addresses yesterday's pending items.
        if name == "day-c" {
            let pending = long_words(&pending_part(input.yesterday_ref.as_deref().unwrap_or("")));
            assert!(!pending.is_empty(), "day-c fixture lost its pending items");
            let addressed =
                all_items(&draft).any(|i| long_words(&i.text).iter().any(|w| pending.contains(w)));
            if !addressed {
                failures.push("day-c: no item references yesterday's pending items".into());
            }
        }
    }
    assert!(
        failures.is_empty(),
        "rubric failures ({model}):\n{}",
        failures.join("\n")
    );
}
