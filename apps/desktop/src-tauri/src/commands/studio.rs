//! Report Studio commands: the day's draft and its views, edits, Copy for
//! Email, Export Markdown, Mark as sent and Unmark, Regenerate with
//! Yesterday's Ref and Merge Day, the summarising progress and the
//! unassigned-title rule.
//!
//! Model and event text leaves here as plain strings for React text nodes;
//! the HTML rendering goes only to the clipboard.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use worklens_core::capture::frames;
use worklens_core::eod::drafts::{self, RefSource, StoredDraft};
use worklens_core::eod::model::{EodDraft, EodItem, Project};
use worklens_core::eod::pass2::{self, Pass2Input};
use worklens_core::eod::render::{self, ClientGroup, Format};
use worklens_core::projects;
use worklens_core::reports::sessions;
use worklens_core::rules::browser_title::sanitize_title_pattern;
use worklens_core::rules::project::{self, MAX_PATTERN_BYTES, RuleError, RuleKind, RuleMode};
use worklens_core::session::{Phase, SessionError, SummaryOutcome};
use worklens_core::store::{Store, StoreError};

use crate::core::{AppCore, regenerate_finished};
use crate::error::CommandError;
use crate::ui::UiEvent;

/// Which rendering of the draft is on screen.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ViewKind {
    Client,
    Personal,
}

/// How the Client view groups its bullets.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GroupKind {
    Status,
    Project,
}

impl From<GroupKind> for ClientGroup {
    fn from(g: GroupKind) -> Self {
        match g {
            GroupKind::Status => ClientGroup::ByStatus,
            GroupKind::Project => ClientGroup::ByProject,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ItemView {
    pub text: String,
    pub project_id: Option<i64>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectView {
    pub id: i64,
    pub name: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DraftView {
    pub id: i64,
    pub created_at_ms: i64,
    pub finalized_at_ms: Option<i64>,
    pub done: Vec<ItemView>,
    pub in_progress: Vec<ItemView>,
    pub up_next: Vec<ItemView>,
    /// The projects a title can be assigned to (not archived, by name);
    /// rendered drafts name archived ones too (`projects::all`).
    pub projects: Vec<ProjectView>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct YesterdayRefView {
    pub text: String,
    /// "override" | "finalized"
    pub source: &'static str,
    /// When the finalized report was finalized; `None` for an override.
    pub finalized_at_ms: Option<i64>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionSpanView {
    pub id: i64,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StudioView {
    /// `YYYY-MM-DD`, local.
    pub day: String,
    /// Today's latest draft.
    pub draft: Option<DraftView>,
    pub regenerating: bool,
    pub yesterday_ref: Option<YesterdayRefView>,
    /// Today's recording sessions, oldest first (Merge Day).
    pub sessions: Vec<SessionSpanView>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SectionView {
    pub heading: String,
    pub bullets: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PersonalProjectView {
    /// `None` for Unassigned.
    pub id: Option<i64>,
    pub name: String,
    pub minutes: i64,
    /// Whole percent of the work minutes.
    pub percent: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PersonalView {
    pub projects: Vec<PersonalProjectView>,
    /// The Unassigned summary's top titles (sanitised; never a hidden row's).
    pub unassigned_titles: Vec<String>,
    pub hidden_minutes: i64,
    pub away_minutes: i64,
    pub work_minutes: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CopyResult {
    pub copied: bool,
    /// The plain text to copy by hand when the clipboard failed.
    pub text: Option<String>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProgressView {
    pub resolved: usize,
    pub total: usize,
}

fn item_view(i: &EodItem) -> ItemView {
    ItemView {
        text: i.text.clone(),
        project_id: i.project_id,
    }
}

fn items_view(items: &[EodItem]) -> Vec<ItemView> {
    items.iter().map(item_view).collect()
}

/// Edited items: text trimmed, blank items dropped.
fn items_from(items: Vec<ItemView>) -> Vec<EodItem> {
    items
        .into_iter()
        .filter_map(|i| {
            let text = i.text.trim();
            (!text.is_empty()).then(|| EodItem {
                text: text.to_string(),
                project_id: i.project_id,
            })
        })
        .collect()
}

fn draft_view(d: &StoredDraft, projects: &[Project]) -> DraftView {
    DraftView {
        id: d.id,
        created_at_ms: d.created_at_ms,
        finalized_at_ms: d.finalized_at_ms,
        done: items_view(&d.draft.done),
        in_progress: items_view(&d.draft.in_progress),
        up_next: items_view(&d.draft.up_next),
        projects: projects
            .iter()
            .map(|p| ProjectView {
                id: p.id,
                name: p.name.clone(),
            })
            .collect(),
    }
}

/// A draft id the webview passed that no row has (never deleted, so a bug).
fn unknown_draft(draft_id: i64) -> CommandError {
    tracing::warn!(draft_id, code = "draft_unknown", "unknown draft");
    CommandError::new("internal")
}

fn load_draft(
    store: &Store,
    draft_id: i64,
) -> Result<Result<StoredDraft, CommandError>, StoreError> {
    Ok(drafts::draft_by_id(store, draft_id)?.ok_or_else(|| unknown_draft(draft_id)))
}

/// Whole percent, rounded like `format::format_percentage`.
fn percent(part: i64, total: i64) -> i64 {
    if total <= 0 {
        return 0;
    }
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let pct = (part as f64 / total as f64 * 100.0).round() as i64;
    pct
}

/// The day's pass-2 input of a draft (no Yesterday's Ref; nothing is sent).
/// An open row counts up to now, as the Calendar counts it, so during a
/// recording Personal shows the time so far. It covers every session of the
/// day: a Merge Day selection shapes only what Regenerate sends, never
/// Personal (or its Copy and Export).
fn personal_input(
    core: &AppCore,
    store: &Store,
    d: &StoredDraft,
) -> Result<Pass2Input, StoreError> {
    let range = core.zone.day(d.day);
    let now = core.clock.now_ms();
    pass2::build_input_for_at(store, &range, None, Vec::new(), None, Some(now))
}

/// The draft rendered for `view` in each of `formats`.
async fn render_draft(
    core: &AppCore,
    draft_id: i64,
    view: ViewKind,
    group: GroupKind,
    formats: &[Format],
) -> Result<Vec<String>, CommandError> {
    let formats = formats.to_vec();
    core.session
        .with_store(
            |s| -> Result<Result<Vec<String>, CommandError>, StoreError> {
                let d = match load_draft(s, draft_id)? {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };
                let out = match view {
                    ViewKind::Client => {
                        let projects = projects::all(s)?;
                        formats
                            .iter()
                            .map(|f| render::render_client(&d.draft, &projects, group.into(), *f))
                            .collect()
                    }
                    ViewKind::Personal => {
                        let input = personal_input(core, s, &d)?;
                        formats
                            .iter()
                            .map(|f| render::render_personal(&d.draft, &input, *f))
                            .collect()
                    }
                };
                Ok(Ok(out))
            },
        )
        .await?
}

/// Finalizes `draft_id` now (every other row of its day loses the mark).
async fn finalize(core: &AppCore, draft_id: i64) -> Result<(), CommandError> {
    let now = core.clock.now_ms();
    let found = core
        .session
        .with_store(|s| drafts::finalize(s, draft_id, now))
        .await?;
    if found {
        Ok(())
    } else {
        Err(unknown_draft(draft_id))
    }
}

pub async fn get_studio(core: &AppCore) -> Result<StudioView, CommandError> {
    let today = core.zone.today(core.clock.now_ms());
    let regenerating = core.regenerating();
    let (draft, yesterday, spans) = core
        .session
        .with_store(|s| -> Result<_, StoreError> {
            // Assign targets: archived projects are not offered.
            let targets = projects::list(s)?;
            let draft = drafts::latest_draft(s, today.day)?.map(|d| draft_view(&d, &targets));
            let yesterday = drafts::effective_yesterday_ref(s, today.day)?;
            let spans = sessions::day_sessions(s, &today)?;
            Ok((draft, yesterday, spans))
        })
        .await?;
    Ok(StudioView {
        day: today.day.format("%Y-%m-%d").to_string(),
        draft,
        regenerating,
        yesterday_ref: yesterday.map(|(text, source)| match source {
            RefSource::Override => YesterdayRefView {
                text,
                source: "override",
                finalized_at_ms: None,
            },
            RefSource::Finalized {
                finalized_at_ms, ..
            } => YesterdayRefView {
                text,
                source: "finalized",
                finalized_at_ms: Some(finalized_at_ms),
            },
        }),
        sessions: spans
            .into_iter()
            .map(|s| SessionSpanView {
                id: s.id,
                started_at_ms: s.started_at_ms,
                ended_at_ms: s.ended_at_ms,
            })
            .collect(),
    })
}

/// The Client view's sections (no time information, by construction).
pub async fn get_client_sections(
    core: &AppCore,
    draft_id: i64,
    group: GroupKind,
) -> Result<Vec<SectionView>, CommandError> {
    core.session
        .with_store(
            |s| -> Result<Result<Vec<SectionView>, CommandError>, StoreError> {
                let d = match load_draft(s, draft_id)? {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };
                let projects = projects::all(s)?;
                Ok(Ok(render::client_sections(
                    &d.draft,
                    &projects,
                    group.into(),
                )
                .into_iter()
                .map(|(heading, bullets)| SectionView { heading, bullets })
                .collect()))
            },
        )
        .await?
}

/// Time per project, hidden and away minutes and the unassigned titles of
/// the draft's day.
pub async fn get_personal(core: &AppCore, draft_id: i64) -> Result<PersonalView, CommandError> {
    let input = core
        .session
        .with_store(
            |s| -> Result<Result<Pass2Input, CommandError>, StoreError> {
                let d = match load_draft(s, draft_id)? {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(Ok(personal_input(core, s, &d)?))
            },
        )
        .await??;
    let work = input.work_minutes();
    let unassigned_titles = input
        .project_summaries
        .iter()
        .find(|p| p.project_id.is_none())
        .map(|p| p.top_titles.clone())
        .unwrap_or_default();
    Ok(PersonalView {
        projects: input
            .project_summaries
            .iter()
            .map(|p| PersonalProjectView {
                id: p.project_id,
                name: p.name.clone(),
                minutes: p.minutes,
                percent: percent(p.minutes, work),
            })
            .collect(),
        unassigned_titles,
        hidden_minutes: input.hidden_minutes,
        away_minutes: input.afk_minutes,
        work_minutes: work,
    })
}

/// The user's edit of `draft_id`; its finalized mark stays.
pub async fn save_draft(
    core: &AppCore,
    draft_id: i64,
    done: Vec<ItemView>,
    in_progress: Vec<ItemView>,
    up_next: Vec<ItemView>,
) -> Result<(), CommandError> {
    let draft = EodDraft {
        done: items_from(done),
        in_progress: items_from(in_progress),
        up_next: items_from(up_next),
    };
    let found = core
        .session
        .with_store(|s| drafts::update_content(s, draft_id, &draft))
        .await?;
    if found {
        Ok(())
    } else {
        Err(unknown_draft(draft_id))
    }
}

/// Runs pass 2 again on today: cancels and awaits a running Regenerate,
/// is refused (`invalid_transition`) unless idle or while quitting, then
/// runs on its own task (with the stored Yesterday's Ref override and the
/// Merge Day `sessions`) and emits `Summary{source:"regenerate"}`.
pub async fn regenerate(
    core: &Arc<AppCore>,
    sessions: Option<Vec<i64>>,
) -> Result<(), CommandError> {
    super::session::refuse_while_quitting(core)?;
    let gate = core.regen_gate().await;
    if let Some(done) = core.cancel_regenerate() {
        tracing::info!("regenerate: the running one is cancelled first");
        regenerate_finished(done).await;
    }
    core.refresh_status().await;
    if core.cached_phase() != Phase::Idle || core.is_quitting() {
        tracing::info!("regenerate refused: not idle");
        return Err(CommandError::new("invalid_transition"));
    }
    let Some((id, cancel, done)) = core.try_begin_regenerate() else {
        tracing::info!("regenerate refused: quitting");
        return Err(CommandError::new("invalid_transition"));
    };
    drop(gate);
    let day = core.zone.today(core.clock.now_ms());
    let task_core = core.clone();
    tokio::spawn(async move {
        let core = task_core;
        // Frees the slot and finishes the done watch however the task ends,
        // a panic included, so the next Regenerate is never refused or left
        // waiting behind a dead one.
        let _slot = RegenSlotGuard {
            core: core.clone(),
            id,
            done: Some(done),
        };
        let mut deps = core.pass2_deps(day, cancel).await;
        deps.sessions = sessions;
        // A Start between the idle check and core's own check is a
        // cancellation, not a failure.
        let outcome = match core.session.regenerate(deps).await {
            Err(SessionError::InvalidTransition { .. }) => {
                tracing::info!("regenerate: the session left idle first");
                Ok(SummaryOutcome::Cancelled)
            }
            other => other,
        };
        core.end_regenerate(id);
        if let Err(e) = &outcome {
            core.session_error("regenerate", e).await;
        }
        crate::notices::map::on_stop_outcome(&core, &outcome).await;
        let event = super::session::summary_event("regenerate", &outcome);
        tracing::info!(outcome = event.outcome, error = ?event.error, "regenerate finished");
        core.ui.emit(UiEvent::Summary(event));
        crate::pumps::cap_check(&core).await;
    });
    Ok(())
}

/// Owned by a Regenerate's task: on drop it frees run `id`'s slot (again,
/// harmlessly, after a normal end) and finishes its done watch.
struct RegenSlotGuard {
    core: Arc<AppCore>,
    id: u64,
    done: Option<crate::core::RegenDone>,
}

impl Drop for RegenSlotGuard {
    fn drop(&mut self) {
        self.core.end_regenerate(self.id);
        if let Some(done) = self.done.take() {
            done.finish();
        }
    }
}

/// Cancels the running Regenerate (nothing to do when none runs).
pub async fn cancel_regenerate(core: &AppCore) -> Result<(), CommandError> {
    if core.cancel_regenerate().is_some() {
        tracing::info!("regenerate cancelled by the user");
    }
    Ok(())
}

/// Stores today's Yesterday's Ref override (blank text clears it).
pub async fn set_yesterday_ref(core: &AppCore, text: String) -> Result<(), CommandError> {
    let today = core.zone.today(core.clock.now_ms()).day;
    Ok(core
        .session
        .with_store(|s| drafts::set_yesterday_override(s, today, &text))
        .await?)
}

/// "Reset to finalized": drops today's override.
pub async fn reset_yesterday_ref(core: &AppCore) -> Result<(), CommandError> {
    let today = core.zone.today(core.clock.now_ms()).day;
    core.session
        .with_store(|s| drafts::clear_yesterday_override(s, today))
        .await?;
    Ok(())
}

/// Writes the view on screen to the clipboard as HTML with a plain-text
/// alternative, then finalizes. A clipboard failure finalizes nothing and
/// returns the text for the fallback panel.
pub async fn copy_for_email(
    core: &AppCore,
    draft_id: i64,
    view: ViewKind,
    group: GroupKind,
) -> Result<CopyResult, CommandError> {
    let mut out = render_draft(core, draft_id, view, group, &[Format::Html, Format::Text]).await?;
    let text = out.pop().unwrap_or_default();
    let html = out.pop().unwrap_or_default();
    let written = match core.clipboard() {
        None => Err("no clipboard installed".to_string()),
        Some(clipboard) => {
            let text = text.clone();
            tokio::task::spawn_blocking(move || clipboard.write_html(&html, &text))
                .await
                .unwrap_or_else(|e| Err(format!("clipboard task failed: {e}")))
        }
    };
    match written {
        Ok(()) => {
            finalize(core, draft_id).await?;
            Ok(CopyResult {
                copied: true,
                text: None,
            })
        }
        Err(e) => {
            tracing::warn!(code = "clipboard", error = %e, "copy for email: clipboard unavailable");
            Ok(CopyResult {
                copied: false,
                text: Some(text),
            })
        }
    }
}

/// Export Markdown's copy for a path that is not absolute (mirrored in
/// `copy.ts` as `studio.exportBar.pathFull`).
pub const EXPORT_PATH_FULL: &str = "Choose where to save the report";
/// ... and for another extension than `.md` / `.markdown`
/// (`studio.exportBar.pathMd`).
pub const EXPORT_PATH_MD: &str = "Save the report as a .md file";

/// The file Export Markdown writes: `path` must be absolute; with no
/// extension `.md` is appended; any extension but `md` / `markdown` (any
/// case) is refused.
fn markdown_path(path: PathBuf) -> Result<PathBuf, CommandError> {
    if !path.is_absolute() {
        return Err(CommandError::validation(EXPORT_PATH_FULL));
    }
    match path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
    {
        None => {
            let mut name = path.into_os_string();
            name.push(".md");
            Ok(PathBuf::from(name))
        }
        Some(ext) if ext == "md" || ext == "markdown" => Ok(path),
        Some(_) => Err(CommandError::validation(EXPORT_PATH_MD)),
    }
}

/// Writes the view on screen as Markdown to `path` (the save dialog's
/// choice, checked by [`markdown_path`]), then finalizes.
pub async fn export_markdown(
    core: &AppCore,
    draft_id: i64,
    view: ViewKind,
    group: GroupKind,
    path: PathBuf,
) -> Result<(), CommandError> {
    let path = markdown_path(path)?;
    let markdown = render_draft(core, draft_id, view, group, &[Format::Markdown])
        .await?
        .pop()
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || std::fs::write(&path, markdown))
        .await
        .map_err(|_| CommandError::new("internal"))?
        .map_err(|e| {
            tracing::warn!(code = "io", kind = ?e.kind(), "export markdown failed");
            CommandError::new("io")
        })?;
    finalize(core, draft_id).await
}

pub async fn mark_as_sent(core: &AppCore, draft_id: i64) -> Result<(), CommandError> {
    finalize(core, draft_id).await
}

/// Clears the finalized mark on every draft row of today.
pub async fn unmark_today(core: &AppCore) -> Result<(), CommandError> {
    let today = core.zone.today(core.clock.now_ms()).day;
    let n = core
        .session
        .with_store(|s| drafts::unfinalize(s, today))
        .await?;
    tracing::info!(rows = n, "today unmarked");
    Ok(())
}

/// The summarising session's batches; `None` unless summarising.
pub async fn summary_progress(core: &AppCore) -> Result<Option<ProgressView>, CommandError> {
    let view = core.refresh_status().await;
    if core.cached_phase() != Phase::Summarizing {
        return Ok(None);
    }
    let Some(session_id) = view.session_id else {
        return Ok(None);
    };
    let p = core
        .session
        .with_store(|s| frames::batch_progress(s, session_id))
        .await?;
    Ok(Some(ProgressView {
        resolved: p.resolved,
        total: p.total,
    }))
}

/// Cuts `pattern` to at most [`MAX_PATTERN_BYTES`] bytes on a char boundary.
fn cap_bytes(mut pattern: String) -> String {
    if pattern.len() > MAX_PATTERN_BYTES {
        let mut cut = MAX_PATTERN_BYTES;
        while !pattern.is_char_boundary(cut) {
            cut -= 1;
        }
        pattern.truncate(cut);
    }
    pattern
}

/// An unassigned title dropped on (or assigned to) a project: stores a
/// title substring rule, so the time moves there from now on.
pub async fn assign_title(
    core: &AppCore,
    title: String,
    project_id: i64,
) -> Result<(), CommandError> {
    let pattern = cap_bytes(sanitize_title_pattern("", &title, MAX_PATTERN_BYTES));
    let stored = core
        .session
        .with_store(|s| {
            project::insert_rule(
                s,
                &pattern,
                RuleKind::Title,
                RuleMode::Substring,
                project_id,
            )
        })
        .await;
    match stored {
        Ok(_) => Ok(()),
        Err(RuleError::Store(e)) => Err(e.into()),
        Err(e) => {
            tracing::warn!(error = %e, code = "title_rule_refused", "title rule refused");
            Err(CommandError::new("validation"))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::NaiveDate;
    use worklens_core::eod::pass2::parse_draft;
    use worklens_core::fixtures::FixtureDay;
    use worklens_core::llm::types::{LlmCompletion, LlmUsage};
    use worklens_core::rules::project::{EventFacts, Source, resolve_project};

    use super::*;
    use crate::commands::session::{cancel_summary, start_session, stop_and_summarize};
    use crate::testing::{NeverLlm, T0, TestCore, eventually, eventually_async, settle};

    /// Records every write; fails while `fail` is set.
    #[derive(Default)]
    struct FakeClipboard {
        writes: Mutex<Vec<(String, String)>>,
        fail: std::sync::atomic::AtomicBool,
    }

    impl FakeClipboard {
        fn writes(&self) -> Vec<(String, String)> {
            self.writes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
    }

    impl crate::clipboard::Clipboard for FakeClipboard {
        fn write_html(&self, html: &str, text: &str) -> Result<(), String> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("fake: no clipboard manager".into());
            }
            self.writes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((html.into(), text.into()));
            Ok(())
        }
    }

    fn with_clipboard() -> (TestCore, Arc<FakeClipboard>) {
        let t = TestCore::build();
        let fake = Arc::new(FakeClipboard::default());
        t.core.install_clipboard(fake.clone());
        (t, fake)
    }

    fn item(text: &str, p: Option<i64>) -> EodItem {
        EodItem {
            text: text.into(),
            project_id: p,
        }
    }

    fn sample() -> EodDraft {
        EodDraft {
            done: vec![item("Shipped the Client A report", Some(1))],
            in_progress: vec![item("Reviewing <b>Project B</b> & co", None)],
            up_next: vec![],
        }
    }

    fn today(t: &TestCore) -> NaiveDate {
        t.core.zone.today(T0).day
    }

    async fn add_draft(t: &TestCore, day: NaiveDate, draft: &EodDraft, at: i64) -> i64 {
        let draft = draft.clone();
        t.core
            .session
            .with_store(move |s| drafts::insert_draft(s, day, &draft, Some("m"), None, at))
            .await
            .expect("draft")
    }

    async fn add_project(t: &TestCore, name: &str) -> i64 {
        let name = name.to_string();
        t.core
            .session
            .with_store(move |s| projects::create(s, &name))
            .await
            .expect("project")
    }

    async fn stored(t: &TestCore, id: i64) -> StoredDraft {
        t.core
            .session
            .with_store(|s| drafts::draft_by_id(s, id))
            .await
            .expect("read")
            .expect("row")
    }

    async fn draft_ids(t: &TestCore) -> Vec<i64> {
        t.core
            .session
            .with_store(|s| {
                (1..=20)
                    .filter(|id| drafts::draft_by_id(s, *id).expect("read").is_some())
                    .collect()
            })
            .await
    }

    /// `\d{1,2}:\d{2}` anywhere in `s`.
    fn has_clock_time(s: &str) -> bool {
        let b = s.as_bytes();
        (1..b.len()).any(|i| {
            b[i] == b':'
                && b[i - 1].is_ascii_digit()
                && b.get(i + 1).is_some_and(u8::is_ascii_digit)
                && b.get(i + 2).is_some_and(u8::is_ascii_digit)
        })
    }

    const DRAFT_JSON: &str = r#"{"done":[{"text":"Regenerated Client A notes","projectId":null}],"inProgress":[],"upNext":[]}"#;

    fn completion() -> LlmCompletion {
        LlmCompletion {
            content: DRAFT_JSON.into(),
            model: "m-pass2".into(),
            usage: LlmUsage {
                prompt_tokens: 10,
                completion_tokens: 5,
                total_tokens: 15,
                cost_usd: Some(0.0001),
            },
        }
    }

    #[test]
    fn the_clock_time_check_finds_times() {
        assert!(has_clock_time("at 9:05 today"));
        assert!(has_clock_time("17:42"));
        assert!(!has_clock_time("ratio 3:1 and 2h 34m"));
        assert!(!has_clock_time("no times"));
    }

    #[tokio::test]
    async fn copy_writes_html_and_text_and_finalizes() {
        let (t, clip) = with_clipboard();
        let id = add_draft(&t, today(&t), &sample(), T0).await;
        let got = copy_for_email(&t.core, id, ViewKind::Client, GroupKind::Status)
            .await
            .expect("copy");
        assert_eq!(
            got,
            CopyResult {
                copied: true,
                text: None
            }
        );
        let writes = clip.writes();
        assert_eq!(writes.len(), 1);
        let (html, text) = &writes[0];
        assert!(html.contains("<h3>Completed</h3>"), "{html}");
        assert!(
            html.contains("Reviewing &lt;b&gt;Project B&lt;/b&gt; &amp; co"),
            "escaped: {html}"
        );
        assert!(
            text.starts_with("Completed\n\n- Shipped the Client A report"),
            "{text}"
        );
        assert!(
            text.contains("- Reviewing <b>Project B</b> & co"),
            "raw text: {text}"
        );
        assert_eq!(stored(&t, id).await.finalized_at_ms, Some(T0));

        // The Personal view on screen is what gets copied.
        copy_for_email(&t.core, id, ViewKind::Personal, GroupKind::Status)
            .await
            .expect("copy personal");
        let (_, text) = clip.writes().pop().expect("second write");
        assert!(text.contains("Time\n\n"), "{text}");
        assert!(text.contains("- Hidden: "), "{text}");
    }

    #[tokio::test]
    async fn clipboard_failure_offers_the_text_and_does_not_finalize() {
        let (t, clip) = with_clipboard();
        clip.fail.store(true, std::sync::atomic::Ordering::SeqCst);
        let id = add_draft(&t, today(&t), &sample(), T0).await;
        let got = copy_for_email(&t.core, id, ViewKind::Client, GroupKind::Status)
            .await
            .expect("copy answers");
        assert!(!got.copied);
        let text = got.text.expect("the text to copy by hand");
        assert!(text.contains("- Shipped the Client A report"));
        assert!(!text.contains("<h3>"), "plain text, not HTML");
        assert_eq!(stored(&t, id).await.finalized_at_ms, None, "not final");

        // Mark as sent still works.
        mark_as_sent(&t.core, id).await.expect("mark");
        assert_eq!(stored(&t, id).await.finalized_at_ms, Some(T0));

        // No clipboard installed at all behaves the same.
        let bare = TestCore::build();
        let id = add_draft(&bare, today(&bare), &sample(), T0).await;
        let got = copy_for_email(&bare.core, id, ViewKind::Client, GroupKind::Status)
            .await
            .expect("copy answers");
        assert!(!got.copied && got.text.is_some());
        assert_eq!(stored(&bare, id).await.finalized_at_ms, None);
    }

    #[tokio::test]
    async fn export_writes_markdown_then_finalizes() {
        let (t, _clip) = with_clipboard();
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("worklens-2027-01-15.md");
        let id = add_draft(&t, today(&t), &sample(), T0).await;
        export_markdown(
            &t.core,
            id,
            ViewKind::Client,
            GroupKind::Status,
            path.clone(),
        )
        .await
        .expect("export");
        let written = std::fs::read_to_string(&path).expect("file");
        assert!(
            written.starts_with("### Completed\n\n- Shipped the Client A report\n"),
            "{written}"
        );
        assert_eq!(stored(&t, id).await.finalized_at_ms, Some(T0));

        // A path that cannot be written is `io` and finalizes nothing.
        let other = add_draft(&t, today(&t), &sample(), T0 + 1).await;
        let err = export_markdown(
            &t.core,
            other,
            ViewKind::Client,
            GroupKind::Status,
            dir.path().join("missing").join("x.md"),
        )
        .await
        .expect_err("no such directory");
        assert_eq!(err.code, "io");
        assert_eq!(stored(&t, other).await.finalized_at_ms, None);
        assert_eq!(
            stored(&t, id).await.finalized_at_ms,
            Some(T0),
            "still final"
        );
    }

    #[tokio::test]
    async fn mark_as_sent_finalizes() {
        let t = TestCore::build();
        let id = add_draft(&t, today(&t), &sample(), T0).await;
        t.at_minute(5);
        mark_as_sent(&t.core, id).await.expect("mark");
        assert_eq!(stored(&t, id).await.finalized_at_ms, Some(T0 + 5 * 60_000));
        let err = mark_as_sent(&t.core, 999).await.expect_err("unknown");
        assert_eq!(err.code, "internal");
    }

    #[tokio::test]
    async fn unmark_clears_every_row_of_today() {
        let t = TestCore::build();
        let day = today(&t);
        let earlier = day.pred_opt().expect("yesterday");
        let old = add_draft(&t, earlier, &sample(), T0 - 86_400_000).await;
        mark_as_sent(&t.core, old).await.expect("final earlier day");
        let a = add_draft(&t, day, &sample(), T0).await;
        let b = add_draft(&t, day, &sample(), T0 + 1).await;
        // Two finalized rows of today at once (finalize keeps one, so they
        // are marked directly, as an import or an older build could leave).
        t.core
            .session
            .with_store(|s| {
                assert!(drafts::set_finalized_at_unchecked(s, a, T0).expect("a"));
                assert!(drafts::set_finalized_at_unchecked(s, b, T0 + 1).expect("b"));
            })
            .await;
        assert!(stored(&t, a).await.finalized_at_ms.is_some());
        assert!(stored(&t, b).await.finalized_at_ms.is_some());
        let studio = get_studio(&t.core).await.expect("studio");
        assert_eq!(studio.draft.and_then(|d| d.finalized_at_ms), Some(T0 + 1));

        unmark_today(&t.core).await.expect("unmark");
        assert_eq!(stored(&t, a).await.finalized_at_ms, None);
        assert_eq!(stored(&t, b).await.finalized_at_ms, None);
        assert!(
            stored(&t, old).await.finalized_at_ms.is_some(),
            "other days untouched"
        );
        // Tomorrow's Yesterday's Ref falls back to the earlier day.
        let tomorrow = day.succ_opt().expect("tomorrow");
        let r = t
            .core
            .session
            .with_store(|s| drafts::yesterday_ref(s, tomorrow))
            .await
            .expect("ref")
            .expect("a finalized row");
        assert_eq!(r.id, old);
    }

    #[tokio::test]
    async fn second_regenerate_cancels_the_first_and_leaves_one_row() {
        let t = TestCore::build();
        let day = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &day, T0)
            .await
            .expect("manual task");
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        regenerate(&t.core, None).await.expect("first");
        assert!(
            eventually(|| never.requests() == 1).await,
            "first is waiting"
        );
        assert!(t.core.regenerating());

        t.llm.push_complete(Ok(completion()));
        t.core.llm.set(Some(t.llm.clone()));
        regenerate(&t.core, None).await.expect("second");
        assert!(eventually(|| t.sink.summaries().len() == 2).await);
        let s = t.sink.summaries();
        assert_eq!((s[0].source, s[0].outcome), ("regenerate", "cancelled"));
        assert_eq!((s[1].source, s[1].outcome), ("regenerate", "drafted"));
        assert_eq!(
            draft_ids(&t).await,
            vec![s[1].draft_id.expect("id")],
            "one row"
        );
        assert!(eventually(|| !t.core.regenerating()).await);
        let studio = get_studio(&t.core).await.expect("studio");
        assert_eq!(
            studio.draft.expect("draft").done[0].text,
            "Regenerated Client A notes"
        );
    }

    #[tokio::test]
    async fn regenerate_is_refused_while_summarizing() {
        let t = TestCore::build();
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        start_session(&t.core).await.expect("start");
        let day = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &day, T0)
            .await
            .expect("manual task");
        stop_and_summarize(&t.core).await.expect("stop");
        let err = regenerate(&t.core, None).await.expect_err("refused");
        assert_eq!(err.code, "invalid_transition");
        assert!(
            eventually(|| never.requests() == 1).await,
            "the Stop's pass 2"
        );
        let err = regenerate(&t.core, None).await.expect_err("still refused");
        assert_eq!(err.code, "invalid_transition");
        assert!(!t.core.regenerating());
        cancel_summary(&t.core).await.expect("cancel");
        assert!(eventually(|| !t.sink.summaries().is_empty()).await);
        settle().await;
        assert!(
            t.sink.summaries().iter().all(|s| s.source == "stop"),
            "no regenerate ran"
        );
        assert_eq!(never.requests(), 1);

        // While recording, too.
        let t = TestCore::build();
        start_session(&t.core).await.expect("start");
        let err = regenerate(&t.core, None).await.expect_err("recording");
        assert_eq!(err.code, "invalid_transition");
    }

    #[tokio::test]
    async fn start_cancels_a_running_regenerate() {
        let t = TestCore::build();
        let day = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &day, T0)
            .await
            .expect("manual task");
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        regenerate(&t.core, None).await.expect("regenerate");
        assert!(eventually(|| never.requests() == 1).await);
        start_session(&t.core).await.expect("start");
        assert!(eventually(|| !t.sink.summaries().is_empty()).await);
        let s = t.sink.summaries();
        assert_eq!((s[0].source, s[0].outcome), ("regenerate", "cancelled"));
        assert!(eventually(|| !t.core.regenerating()).await);
        assert!(draft_ids(&t).await.is_empty(), "no draft row");
    }

    #[tokio::test]
    async fn exit_cancels_and_awaits_a_running_regenerate() {
        let t = TestCore::build();
        let day = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &day, T0)
            .await
            .expect("manual task");
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        regenerate(&t.core, None).await.expect("regenerate");
        assert!(eventually(|| never.requests() == 1).await);
        assert!(t.core.shutdown_once().await);
        // Awaited before the shutdown returned.
        assert!(!t.core.regenerating());
        let s = t.sink.summaries();
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].source, s[0].outcome), ("regenerate", "cancelled"));
        assert!(draft_ids(&t).await.is_empty());
        let err = regenerate(&t.core, None).await.expect_err("quitting");
        assert_eq!(err.code, "invalid_transition");
    }

    /// Records one session with a manual task titled `title` and stops it
    /// (pass 2 answers from the fake); the session's id.
    async fn record_session(t: &TestCore, title: &str, minute: i64) -> i64 {
        t.at_minute(minute);
        let view = start_session(&t.core).await.expect("start");
        let id = view.session_id.expect("session id");
        let now = T0 + minute * 60_000;
        let day = t.core.zone.today(now);
        t.core
            .session
            .add_manual_task(title, 10, &day, now)
            .await
            .expect("manual task");
        t.at_minute(minute + 10);
        let before = t.sink.summaries().len();
        t.llm.push_complete(Ok(completion()));
        stop_and_summarize(&t.core).await.expect("stop");
        assert!(eventually(|| t.sink.summaries().len() == before + 1).await);
        assert!(eventually(|| t.core.cached_status().phase == "idle").await);
        id
    }

    #[tokio::test]
    async fn regenerate_sends_the_merge_day_sessions_and_the_override() {
        let t = TestCore::build();
        let first = record_session(&t, "Morning work on Client A", 0).await;
        let second = record_session(&t, "Afternoon work on Project B", 60).await;
        let spans: Vec<i64> = get_studio(&t.core)
            .await
            .expect("studio")
            .sessions
            .iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(spans, vec![first, second]);
        let day = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task(
                "Offline call with Example Corp",
                15,
                &day,
                T0 + 120 * 60_000,
            )
            .await
            .expect("unsessioned manual task");
        set_yesterday_ref(&t.core, "Done: edited by hand".into())
            .await
            .expect("override");
        t.llm.push_complete(Ok(completion()));
        let before = t.sink.summaries().len();
        regenerate(&t.core, Some(vec![second]))
            .await
            .expect("regenerate");
        assert!(eventually(|| t.sink.summaries().len() == before + 1).await);
        assert_eq!(t.sink.summaries()[before].outcome, "drafted");
        let body = t.llm.requests().pop().expect("a request").user_text;
        assert!(
            body.contains("Done: edited by hand"),
            "the override is sent"
        );
        assert!(
            body.contains("Afternoon work on Project B"),
            "the selected session"
        );
        assert!(
            !body.contains("Morning work on Client A"),
            "the unselected session is left out"
        );
        assert!(
            body.contains("Offline call with Example Corp"),
            "unsessioned manual rows stay"
        );
    }

    #[tokio::test]
    async fn quitting_after_the_slot_is_taken_refuses_the_regenerate() {
        let t = TestCore::build();
        let (id, _cancel, done) = t.core.try_begin_regenerate().expect("not quitting");
        t.core.end_regenerate(id);
        done.finish();
        t.core.mark_quitting();
        assert!(
            t.core.try_begin_regenerate().is_none(),
            "an exit that began meanwhile wins"
        );
        assert!(!t.core.regenerating(), "the slot is freed");
    }

    #[tokio::test]
    async fn export_refuses_relative_paths_and_other_extensions() {
        let (t, _clip) = with_clipboard();
        let dir = tempfile::tempdir().expect("temp dir");
        let id = add_draft(&t, today(&t), &sample(), T0).await;
        let export =
            |path: PathBuf| export_markdown(&t.core, id, ViewKind::Client, GroupKind::Status, path);
        let err = export(PathBuf::from("report.md"))
            .await
            .expect_err("relative");
        assert_eq!(
            (err.code, err.message.as_str()),
            ("validation", EXPORT_PATH_FULL)
        );
        for bad in ["report.html", "report.md.exe", "notes.txt"] {
            let err = export(dir.path().join(bad)).await.expect_err(bad);
            assert_eq!(
                (err.code, err.message.as_str()),
                ("validation", EXPORT_PATH_MD),
                "{bad}"
            );
            assert!(!dir.path().join(bad).exists());
        }
        assert_eq!(
            stored(&t, id).await.finalized_at_ms,
            None,
            "nothing finalized"
        );
        export(dir.path().join("plain"))
            .await
            .expect("no extension");
        assert!(dir.path().join("plain.md").exists(), ".md appended");
        assert!(!dir.path().join("plain").exists());
        export(dir.path().join("Report.MARKDOWN"))
            .await
            .expect("markdown, any case");
        assert!(dir.path().join("Report.MARKDOWN").exists());
        assert_eq!(stored(&t, id).await.finalized_at_ms, Some(T0));
    }

    #[tokio::test]
    async fn cancel_regenerate_cancels_the_running_one() {
        let t = TestCore::build();
        let day = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &day, T0)
            .await
            .expect("manual task");
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        cancel_regenerate(&t.core).await.expect("nothing to cancel");
        regenerate(&t.core, None).await.expect("regenerate");
        assert!(get_studio(&t.core).await.expect("studio").regenerating);
        assert!(eventually(|| never.requests() == 1).await);
        cancel_regenerate(&t.core).await.expect("cancel");
        assert!(eventually(|| t.sink.summaries().len() == 1).await);
        assert_eq!(t.sink.summaries()[0].outcome, "cancelled");
        assert!(eventually(|| !t.core.regenerating()).await);
    }

    /// An LLM whose every call panics (a bug deep in a regenerate's task).
    struct PanicLlm;

    impl worklens_core::llm::LlmClient for PanicLlm {
        fn complete<'a>(
            &'a self,
            _req: &'a worklens_core::llm::types::LlmRequest,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<LlmCompletion, worklens_core::llm::error::LlmError>,
        > {
            Box::pin(async { panic!("the model call panicked") })
        }
        fn key_info<'a>(
            &'a self,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<worklens_core::llm::KeyInfo, worklens_core::llm::error::LlmError>,
        > {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn a_panicked_regenerate_frees_its_slot() {
        let t = TestCore::build();
        let day = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &day, T0)
            .await
            .expect("manual task");
        t.core.llm.set(Some(Arc::new(PanicLlm)));
        regenerate(&t.core, None).await.expect("regenerate");
        assert!(
            eventually(|| !t.core.regenerating()).await,
            "the slot is freed"
        );
        // Another Regenerate is not blocked behind the dead one.
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        tokio::time::timeout(std::time::Duration::from_secs(5), regenerate(&t.core, None))
            .await
            .expect("not blocked")
            .expect("regenerate");
        assert!(eventually(|| never.requests() == 1).await);
    }

    #[tokio::test]
    async fn summary_progress_only_while_summarizing() {
        let t = TestCore::build();
        assert_eq!(summary_progress(&t.core).await.expect("idle"), None);
        start_session(&t.core).await.expect("start");
        assert_eq!(summary_progress(&t.core).await.expect("recording"), None);
        let never = Arc::new(NeverLlm::default());
        t.core.llm.set(Some(never.clone()));
        let day = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &day, T0)
            .await
            .expect("manual task");
        stop_and_summarize(&t.core).await.expect("stop");
        assert_eq!(
            summary_progress(&t.core).await.expect("summarizing"),
            Some(ProgressView {
                resolved: 0,
                total: 0
            })
        );
        cancel_summary(&t.core).await.expect("cancel");
        let core = t.core.clone();
        assert!(
            eventually_async(|| {
                let core = core.clone();
                async move { summary_progress(&core).await.ok() == Some(None) }
            })
            .await,
            "none once idle"
        );
    }

    #[tokio::test]
    async fn assign_title_writes_a_title_substring_rule() {
        let t = TestCore::build();
        let p = add_project(&t, "Client A").await;
        assign_title(&t.core, "  Quarterly plan.odt  ".into(), p)
            .await
            .expect("assigned");
        let rules = t
            .core
            .session
            .with_store(project::list_rules)
            .await
            .expect("rules");
        assert_eq!(rules.len(), 1);
        assert_eq!((rules[0].kind, rules[0].project_id), (RuleKind::Title, p));
        let facts = |title| EventFacts {
            source: Source::Shell,
            app_id: Some("libreoffice"),
            title: Some(title),
            url: None,
        };
        assert_eq!(
            resolve_project(&rules, &facts("Notes - quarterly PLAN.odt - LibreOffice")),
            Some(p),
            "a case-insensitive substring"
        );
        assert_eq!(resolve_project(&rules, &facts("Other")), None);

        // A 1 KB multibyte title is cut to the pattern limit, not refused.
        let long = "é".repeat(1024);
        assign_title(&t.core, long, p).await.expect("long title");
        let err = assign_title(&t.core, "   ".into(), p)
            .await
            .expect_err("blank");
        assert_eq!(err.code, "validation");
    }

    #[tokio::test]
    async fn personal_view_lists_projects_hidden_away_and_unassigned_titles() {
        let t = TestCore::build();
        let p = add_project(&t, "Client A").await;
        let day = t.core.zone.today(T0);
        t.core
            .session
            .add_manual_task("Reviewed Project B", 30, &day, T0)
            .await
            .expect("manual task");
        let id = add_draft(&t, day.day, &sample(), T0).await;
        let v = get_personal(&t.core, id).await.expect("personal");
        assert_eq!(v.hidden_minutes, 0);
        assert_eq!(v.away_minutes, 0);
        assert_eq!(
            v.work_minutes,
            v.projects.iter().map(|p| p.minutes).sum::<i64>()
        );
        assert!(
            v.projects
                .iter()
                .all(|row| row.id != Some(p) || row.name == "Client A")
        );
        let studio = get_studio(&t.core).await.expect("studio");
        assert_eq!(
            studio.draft.expect("draft").projects,
            vec![ProjectView {
                id: p,
                name: "Client A".into()
            }]
        );
    }

    #[tokio::test]
    async fn personal_view_counts_the_open_row_up_to_now() {
        let t = TestCore::build();
        let now = worklens_core::time::Clock::now_ms(&t.clock);
        let clock = Arc::new(t.clock.clone());
        t.core
            .session
            .with_store(move |s| {
                let mut log = worklens_core::events::EventLog::new(clock);
                let focus = worklens_core::events::ShellFocus {
                    wm_class: Some("code".into()),
                    title: Some("Doc".into()),
                    window_id: Some(1),
                    hidden: false,
                    hidden_reason: None,
                    ts_ms: now - 30 * 60_000,
                };
                log.on_shell_focus(s, &focus).expect("focus"); // still open
            })
            .await;
        let id = add_draft(&t, t.core.zone.today(now).day, &sample(), now).await;
        let v = get_personal(&t.core, id).await.expect("personal");
        // As the Calendar counts it: the recording so far, not an empty row.
        assert_eq!(v.work_minutes, 30);
    }

    #[tokio::test]
    async fn draft_projects_offer_only_unarchived_ones() {
        let t = TestCore::build();
        let b = add_project(&t, "Project B").await;
        let a = add_project(&t, "Client A").await;
        t.core
            .session
            .with_store(|s| {
                s.test_conn()
                    .execute("UPDATE projects SET archived = 1 WHERE id = ?1", [b])
                    .expect("archived")
            })
            .await;
        add_draft(&t, today(&t), &sample(), T0).await;
        let studio = get_studio(&t.core).await.expect("studio");
        assert_eq!(
            studio.draft.expect("draft").projects,
            vec![ProjectView {
                id: a,
                name: "Client A".into()
            }],
            "an archived project is no assign target"
        );
    }

    #[tokio::test]
    async fn save_draft_keeps_the_mark_and_drops_blank_items() {
        let t = TestCore::build();
        let id = add_draft(&t, today(&t), &sample(), T0).await;
        mark_as_sent(&t.core, id).await.expect("mark");
        save_draft(
            &t.core,
            id,
            vec![ItemView {
                text: "  Edited  ".into(),
                project_id: Some(1),
            }],
            vec![ItemView {
                text: "   ".into(),
                project_id: None,
            }],
            vec![],
        )
        .await
        .expect("save");
        let d = stored(&t, id).await;
        assert_eq!(d.draft.done, vec![item("Edited", Some(1))]);
        assert!(d.draft.in_progress.is_empty());
        assert_eq!(d.finalized_at_ms, Some(T0));
    }

    #[tokio::test]
    async fn yesterday_ref_override_and_reset() {
        let t = TestCore::build();
        let day = today(&t);
        let earlier = add_draft(&t, day.pred_opt().expect("y"), &sample(), T0 - 9_000).await;
        mark_as_sent(&t.core, earlier).await.expect("final");
        let r = get_studio(&t.core)
            .await
            .expect("studio")
            .yesterday_ref
            .expect("ref");
        assert_eq!((r.source, r.finalized_at_ms), ("finalized", Some(T0)));
        set_yesterday_ref(&t.core, "Done: by hand".into())
            .await
            .expect("set");
        let r = get_studio(&t.core)
            .await
            .expect("studio")
            .yesterday_ref
            .expect("ref");
        assert_eq!(
            (r.text.as_str(), r.source, r.finalized_at_ms),
            ("Done: by hand", "override", None)
        );
        reset_yesterday_ref(&t.core).await.expect("reset");
        let r = get_studio(&t.core)
            .await
            .expect("studio")
            .yesterday_ref
            .expect("ref");
        assert_eq!(r.source, "finalized");
    }

    #[tokio::test]
    async fn client_html_never_contains_clock_times() {
        let days = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/days");
        for name in ["day-a", "day-b", "day-c", "injected-title"] {
            let (t, clip) = with_clipboard();
            let fixture: FixtureDay = serde_json::from_str(
                &std::fs::read_to_string(days.join(format!("{name}.json"))).expect("day"),
            )
            .expect("fixture");
            let input = Pass2Input::from_fixture(&fixture).expect("input");
            let content =
                std::fs::read_to_string(days.join(format!("{name}.pass2.json"))).expect("pass2");
            let draft = parse_draft(&content, &input).expect("draft");
            for p in &input.projects {
                assert_eq!(add_project(&t, &p.name).await, p.id, "fixture ids in order");
            }
            let id = add_draft(&t, today(&t), &draft, T0).await;
            for group in [GroupKind::Status, GroupKind::Project] {
                copy_for_email(&t.core, id, ViewKind::Client, group)
                    .await
                    .expect("copy");
                let (html, text) = clip.writes().pop().expect("written");
                assert!(!html.is_empty() && !text.is_empty());
                assert!(!has_clock_time(&html), "{name} {group:?} html: {html}");
                assert!(!has_clock_time(&text), "{name} {group:?} text: {text}");
                let sections = get_client_sections(&t.core, id, group)
                    .await
                    .expect("sections");
                for s in sections {
                    assert!(!has_clock_time(&s.heading));
                    assert!(s.bullets.iter().all(|b| !has_clock_time(b)), "{name}");
                }
            }
        }
    }
}
