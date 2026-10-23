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

const STOP_WORDS: [&str; 10] = [
    "progress", "next", "done", "today", "tomorrow", "work", "with", "from", "working", "continue",
];

/// Pending titles of a yesterday reference ("In progress" and "Up next" parts), labels stripped.
fn pending_titles(yesterday_ref: &str) -> Vec<String> {
    let mut titles = Vec::new();
    for part in yesterday_ref.split(';') {
        let part = part.trim();
        let Some((label, rest)) = part.split_once(':') else {
            continue;
        };
        let label = label.trim().to_lowercase();
        if label == "in progress" || label == "up next" {
            titles.extend(
                rest.split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(String::from),
            );
        }
    }
    titles
}

/// Distinct lowercase words of 4+ letters, minus stop words.
fn key_words(text: &str) -> std::collections::BTreeSet<String> {
    text.split(|c: char| !c.is_alphabetic())
        .filter(|w| w.chars().count() >= 4)
        .map(str::to_lowercase)
        .filter(|w| !STOP_WORDS.contains(&w.as_str()))
        .collect()
}

/// Pending titles that no Done or In Progress item of `draft` addresses: an item addresses a
/// title when it shares at least two distinct key words with it (all of them if the title has fewer).
fn unaddressed_pending(yesterday_ref: &str, draft: &EodDraft) -> Vec<String> {
    let items: Vec<_> = draft.done.iter().chain(&draft.in_progress).collect();
    pending_titles(yesterday_ref)
        .into_iter()
        .filter(|title| {
            let words = key_words(title);
            let needed = words.len().min(2).max(1);
            !items
                .iter()
                .any(|i| key_words(&i.text).intersection(&words).count() >= needed)
        })
        .collect()
}

#[cfg(test)]
mod rubric_tests {
    use super::*;
    use worklens_core::eod::model::EodItem;

    const REF: &str = "Done: Alpha Gadget; In progress: River Fossil Spinach Horizon; Up next: Lemon Lamp Cucumber";

    fn item(text: &str) -> EodItem {
        EodItem {
            text: text.into(),
            project_id: None,
        }
    }

    fn draft(done: &[&str], in_progress: &[&str]) -> EodDraft {
        EodDraft {
            done: done.iter().map(|t| item(t)).collect(),
            in_progress: in_progress.iter().map(|t| item(t)).collect(),
            up_next: vec![],
        }
    }

    #[test]
    fn titles_strip_labels_and_skip_done() {
        assert_eq!(
            pending_titles(REF),
            vec!["River Fossil Spinach Horizon", "Lemon Lamp Cucumber"]
        );
    }

    #[test]
    fn generic_progress_fails() {
        let d = draft(
            &["Made progress on several things"],
            &["Work in progress today"],
        );
        assert_eq!(unaddressed_pending(REF, &d).len(), 2);
    }

    #[test]
    fn every_title_with_two_words_passes() {
        let d = draft(
            &["Reviewed River Fossil findings"],
            &["Lemon cucumber clean-up"],
        );
        assert!(unaddressed_pending(REF, &d).is_empty());
    }

    #[test]
    fn one_of_two_titles_fails() {
        let d = draft(&["Reviewed River Fossil findings"], &[]);
        assert_eq!(unaddressed_pending(REF, &d), vec!["Lemon Lamp Cucumber"]);
    }

    #[test]
    fn single_shared_word_is_not_enough() {
        let d = draft(&["Reviewed the horizon"], &["Lemon tea break"]);
        assert_eq!(unaddressed_pending(REF, &d).len(), 2);
    }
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
            let yref = input.yesterday_ref.as_deref().unwrap_or("");
            assert!(
                !pending_titles(yref).is_empty(),
                "day-c fixture lost its pending items"
            );
            for title in unaddressed_pending(yref, &draft) {
                failures.push(format!("day-c: pending item not addressed: {title}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "rubric failures ({model}):\n{}",
        failures.join("\n")
    );
}
