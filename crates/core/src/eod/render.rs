//! Client and Personal renderers for an end-of-day draft.

use super::model::{EodDraft, EodItem, Project};
use super::pass2::{Pass2Input, ProjectSummary};

const MS_PER_MIN: i64 = 60_000;

/// How the Client report groups its bullets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientGroup {
    ByStatus,
    ByProject,
}

/// Output markup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Markdown,
    Html,
    Text,
}

/// A heading with its bullets; text is raw and escaped at emit time.
struct Section {
    heading: String,
    bullets: Vec<String>,
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn emit(sections: &[Section], format: Format) -> String {
    let mut blocks: Vec<String> = Vec::new();
    for s in sections.iter().filter(|s| !s.bullets.is_empty()) {
        let block = match format {
            Format::Markdown | Format::Text => {
                let prefix = if format == Format::Markdown {
                    "### "
                } else {
                    ""
                };
                let mut b = format!("{prefix}{}\n\n", s.heading);
                for bullet in &s.bullets {
                    b.push_str(&format!("- {bullet}\n"));
                }
                b
            }
            Format::Html => {
                let mut b = format!("<h3>{}</h3>\n<ul>\n", escape_html(&s.heading));
                for bullet in &s.bullets {
                    b.push_str(&format!("<li>{}</li>\n", escape_html(bullet)));
                }
                b.push_str("</ul>\n");
                b
            }
        };
        blocks.push(block);
    }
    blocks.join("\n")
}

fn texts(items: &[EodItem]) -> Vec<String> {
    items.iter().map(|i| i.text.clone()).collect()
}

fn status_sections(draft: &EodDraft) -> Vec<Section> {
    vec![
        Section {
            heading: "Completed".into(),
            bullets: texts(&draft.done),
        },
        Section {
            heading: "In Progress".into(),
            bullets: texts(&draft.in_progress),
        },
        Section {
            heading: "Up Next".into(),
            bullets: texts(&draft.up_next),
        },
    ]
}

fn project_sections(draft: &EodDraft, projects: &[Project]) -> Vec<Section> {
    let all = draft
        .done
        .iter()
        .chain(&draft.in_progress)
        .chain(&draft.up_next);
    let mut ordered: Vec<&Project> = projects.iter().collect();
    ordered.sort_by_key(|p| p.id);
    let mut sections: Vec<Section> = ordered
        .iter()
        .map(|p| Section {
            heading: p.name.clone(),
            bullets: all
                .clone()
                .filter(|i| i.project_id == Some(p.id))
                .map(|i| i.text.clone())
                .collect(),
        })
        .collect();
    sections.push(Section {
        heading: "Other".into(),
        bullets: all
            .filter(|i| {
                i.project_id
                    .is_none_or(|id| !projects.iter().any(|p| p.id == id))
            })
            .map(|i| i.text.clone())
            .collect(),
    });
    sections
}

/// The Client report's sections as `(heading, bullets)`, non-empty ones
/// only: by status (Completed, In Progress, Up Next) or by project (ordered
/// by id, then "Other" for items with no or an unknown project). The Studio
/// canvas and [`render_client`] both use it.
pub fn client_sections(
    draft: &EodDraft,
    projects: &[Project],
    group: ClientGroup,
) -> Vec<(String, Vec<String>)> {
    let sections = match group {
        ClientGroup::ByStatus => status_sections(draft),
        ClientGroup::ByProject => project_sections(draft, projects),
    };
    sections
        .into_iter()
        .filter(|s| !s.bullets.is_empty())
        .map(|s| (s.heading, s.bullets))
        .collect()
}

/// Client report: prose bullets only, never any time information.
pub fn render_client(
    draft: &EodDraft,
    projects: &[Project],
    group: ClientGroup,
    format: Format,
) -> String {
    let sections: Vec<Section> = client_sections(draft, projects, group)
        .into_iter()
        .map(|(heading, bullets)| Section { heading, bullets })
        .collect();
    emit(&sections, format)
}

/// Personal view: the report plus time per project, hidden and away minutes.
pub fn render_personal(draft: &EodDraft, input: &Pass2Input, format: Format) -> String {
    let mut sections = status_sections(draft);
    let work_ms = input.work_minutes() * MS_PER_MIN;
    let mut summaries: Vec<&ProjectSummary> = input.project_summaries.iter().collect();
    summaries.sort_by_key(|s| std::cmp::Reverse(s.minutes));
    let mut bullets: Vec<String> = summaries
        .iter()
        .map(|s| {
            let ms = s.minutes * MS_PER_MIN;
            format!(
                "{} \u{2014} {} ({})",
                s.name,
                crate::format::format(ms),
                crate::format::format_percentage(ms, work_ms)
            )
        })
        .collect();
    bullets.push(format!(
        "Hidden: {}",
        crate::format::format(input.hidden_minutes * MS_PER_MIN)
    ));
    bullets.push(format!(
        "Away: {}",
        crate::format::format(input.afk_minutes * MS_PER_MIN)
    ));
    sections.push(Section {
        heading: "Time".into(),
        bullets,
    });
    emit(&sections, format)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eod::model::EodItem;

    fn item(text: &str, project_id: Option<i64>) -> EodItem {
        EodItem {
            text: text.into(),
            project_id,
        }
    }

    fn proj(id: i64, name: &str) -> Project {
        Project {
            id,
            name: name.into(),
        }
    }

    fn draft() -> EodDraft {
        EodDraft {
            done: vec![item("Shipped A", Some(2)), item("Shipped B", Some(1))],
            in_progress: vec![item("Doing C", None)],
            up_next: vec![],
        }
    }

    #[test]
    fn by_status_markdown_omits_empty_sections() {
        let out = render_client(
            &draft(),
            &[proj(1, "P1")],
            ClientGroup::ByStatus,
            Format::Markdown,
        );
        assert_eq!(
            out,
            "### Completed\n\n- Shipped A\n- Shipped B\n\n### In Progress\n\n- Doing C\n"
        );
    }

    #[test]
    fn client_sections_omit_empty_and_group_by_project_with_other() {
        let owned = |v: &[(&str, &[&str])]| -> Vec<(String, Vec<String>)> {
            v.iter()
                .map(|(h, b)| (h.to_string(), b.iter().map(|s| s.to_string()).collect()))
                .collect()
        };
        assert_eq!(
            client_sections(&draft(), &[proj(1, "P1")], ClientGroup::ByStatus),
            owned(&[
                ("Completed", &["Shipped A", "Shipped B"]),
                ("In Progress", &["Doing C"]),
            ]),
            "Up Next is empty and omitted"
        );
        let projects = [proj(3, "Gamma"), proj(2, "Beta"), proj(1, "Alpha")];
        assert_eq!(
            client_sections(&draft(), &projects, ClientGroup::ByProject),
            owned(&[
                ("Alpha", &["Shipped B"]),
                ("Beta", &["Shipped A"]),
                ("Other", &["Doing C"]),
            ]),
            "Gamma has no items; ordered by id, Other last"
        );
        let all_known = EodDraft {
            done: vec![item("x", Some(1))],
            ..Default::default()
        };
        assert_eq!(
            client_sections(&all_known, &projects, ClientGroup::ByProject),
            owned(&[("Alpha", &["x"])]),
            "an empty Other is omitted too"
        );
        assert!(client_sections(&EodDraft::default(), &projects, ClientGroup::ByStatus).is_empty());
    }

    #[test]
    fn by_status_text_and_html() {
        let d = EodDraft {
            done: vec![item("a & b", None)],
            ..Default::default()
        };
        assert_eq!(
            render_client(&d, &[], ClientGroup::ByStatus, Format::Text),
            "Completed\n\n- a & b\n"
        );
        assert_eq!(
            render_client(&d, &[], ClientGroup::ByStatus, Format::Html),
            "<h3>Completed</h3>\n<ul>\n<li>a &amp; b</li>\n</ul>\n"
        );
    }

    #[test]
    fn by_project_orders_by_id_then_other() {
        let out = render_client(
            &draft(),
            &[proj(2, "Beta"), proj(1, "Alpha")],
            ClientGroup::ByProject,
            Format::Markdown,
        );
        assert_eq!(
            out,
            "### Alpha\n\n- Shipped B\n\n### Beta\n\n- Shipped A\n\n### Other\n\n- Doing C\n"
        );
    }

    #[test]
    fn by_project_zero_projects_falls_back_to_other() {
        let out = render_client(&draft(), &[], ClientGroup::ByProject, Format::Text);
        assert_eq!(out, "Other\n\n- Shipped A\n- Shipped B\n- Doing C\n");
    }

    #[test]
    fn unknown_project_id_goes_to_other() {
        let d = EodDraft {
            done: vec![item("x", Some(99))],
            ..Default::default()
        };
        let out = render_client(&d, &[proj(1, "A")], ClientGroup::ByProject, Format::Text);
        assert_eq!(out, "Other\n\n- x\n");
    }

    #[test]
    fn html_escapes_everything() {
        let d = EodDraft {
            done: vec![item("<script>alert(\"x\")</script> it's", Some(1))],
            ..Default::default()
        };
        let out = render_client(
            &d,
            &[proj(1, "A<b> & Co")],
            ClientGroup::ByProject,
            Format::Html,
        );
        assert!(!out.contains("<script>"));
        assert!(out.contains("&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; it&#39;s"));
        assert!(out.contains("<h3>A&lt;b&gt; &amp; Co</h3>"));
    }

    #[test]
    fn long_and_unicode_text_pass_through() {
        let long = "x".repeat(200);
        let d = EodDraft {
            done: vec![item(&long, None), item("Café — 日本語 🚀", None)],
            ..Default::default()
        };
        let out = render_client(&d, &[], ClientGroup::ByStatus, Format::Markdown);
        assert!(out.contains(&format!("- {long}\n")));
        assert!(out.contains("- Café — 日本語 🚀\n"));
    }

    #[test]
    fn empty_draft_renders_empty() {
        let out = render_client(
            &EodDraft::default(),
            &[],
            ClientGroup::ByStatus,
            Format::Html,
        );
        assert_eq!(out, "");
    }

    fn input() -> Pass2Input {
        use crate::eod::pass2::ProjectSummary;
        let s = |id, name: &str, minutes| ProjectSummary {
            project_id: id,
            name: name.into(),
            minutes,
            top_titles: vec![],
        };
        Pass2Input {
            day: chrono::NaiveDate::from_ymd_opt(2026, 3, 2).unwrap(),
            projects: vec![proj(1, "Alpha"), proj(2, "Beta")],
            project_summaries: vec![s(Some(1), "Alpha", 60), s(Some(2), "Beta", 180)],
            tasks: vec![],
            manual_tasks: vec![],
            hidden_minutes: 65,
            afk_minutes: 20,
            yesterday_ref: None,
            never_include: vec![],
        }
    }

    #[test]
    fn personal_adds_time_section() {
        let out = render_personal(&draft(), &input(), Format::Markdown);
        assert_eq!(
            out,
            "### Completed\n\n- Shipped A\n- Shipped B\n\n### In Progress\n\n- Doing C\n\n\
             ### Time\n\n- Beta — 3h (75%)\n- Alpha — 1h (25%)\n- Hidden: 1h 5m\n- Away: 20m\n"
        );
    }
}
