//! Golden snapshots of the Client and Personal renderers over the committed fixture days.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use worklens_core::eod::pass2::{Pass2Input, parse_draft};
use worklens_core::eod::render::{ClientGroup, Format, render_client, render_personal};
use worklens_core::fixtures::FixtureDay;

const DAYS: [&str; 4] = ["day-a", "day-b", "day-c", "injected-title"];

fn days_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/days")
}

fn load(name: &str) -> (Pass2Input, worklens_core::eod::model::EodDraft) {
    let day: FixtureDay = serde_json::from_str(
        &std::fs::read_to_string(days_dir().join(format!("{name}.json"))).unwrap(),
    )
    .unwrap();
    let input = Pass2Input::from_fixture(&day).unwrap();
    let content = std::fs::read_to_string(days_dir().join(format!("{name}.pass2.json"))).unwrap();
    let draft = parse_draft(&content, &input).unwrap();
    (input, draft)
}

const FORMATS: [(&str, Format); 3] = [
    ("md", Format::Markdown),
    ("html", Format::Html),
    ("txt", Format::Text),
];
const GROUPS: [(&str, ClientGroup); 2] = [
    ("by_status", ClientGroup::ByStatus),
    ("by_project", ClientGroup::ByProject),
];

#[test]
fn client_goldens() {
    for name in DAYS {
        let (input, draft) = load(name);
        for (gname, group) in GROUPS {
            for (fname, format) in FORMATS {
                let out = render_client(&draft, &input.projects, group, format);
                insta::assert_snapshot!(format!("client_{name}_{gname}_{fname}"), out);
            }
        }
    }
}

#[test]
fn personal_goldens() {
    for name in DAYS {
        let (input, draft) = load(name);
        let out = render_personal(&draft, &input, Format::Markdown);
        insta::assert_snapshot!(format!("personal_{name}_md"), out);
    }
}

#[test]
fn client_renders_never_contain_clock_times() {
    let clock = regex::Regex::new(r"\d{1,2}:\d{2}").unwrap();
    for name in DAYS {
        let (input, draft) = load(name);
        for (_, group) in GROUPS {
            for (_, format) in FORMATS {
                let out = render_client(&draft, &input.projects, group, format);
                assert!(!out.is_empty(), "{name} rendered empty");
                assert!(!clock.is_match(&out), "{name} leaked a clock time:\n{out}");
            }
        }
    }
}
