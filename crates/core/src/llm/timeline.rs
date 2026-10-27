//! Port of V1 `TimelineBuilder`: maps pass-1 tasks onto timestamps and merges them.

use chrono::{DateTime, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Serialize};

use crate::llm::types::{LlmSummary, LlmTask};
use crate::time::Millis;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEntry {
    pub start_ms: Millis,
    pub end_ms: Millis,
    pub title: String,
    pub category: String,
    pub apps: Vec<String>,
    pub details: Vec<String>,
    pub confidence: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchFrame {
    pub index: u32,
    pub captured_at_ms: Millis,
    pub app: Option<String>,
}

/// V1 `Merge` gap: same-title entries closer than this are joined.
const MAX_MERGE_GAP_MS: Millis = 10 * 60 * 1000;

const ALLOWED_CATEGORIES: [&str; 10] = [
    "Development",
    "Meetings",
    "Communication",
    "Research",
    "Writing",
    "Design",
    "Admin",
    "Support",
    "Learning",
    "Other",
];

/// Maps one batch's pass-1 result to timeline entries (V1 `Build` for a single batch).
///
/// Frame indices outside the batch are clamped into it and reversed ranges are
/// swapped; tasks are never dropped for bad indices. `startTime`/`endTime`
/// strings are UTC wall-clock (Task 4 prompts show UTC), never local time.
pub fn build(
    summary: &LlmSummary,
    frames: &[BatchFrame],
    batch_end_ms: Millis,
) -> Vec<TimelineEntry> {
    let ctx = Ctx::new(frames, batch_end_ms);
    let mut entries: Vec<TimelineEntry> = summary
        .tasks
        .iter()
        .filter_map(|t| map_task(t, &ctx))
        .collect();
    entries.sort_by_key(|e| (e.start_ms, e.end_ms));
    merge(entries)
}

/// Joins distinct, trimmed, non-empty overviews (case-insensitive) with a space.
pub fn combine_overviews<I, S>(overviews: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut distinct: Vec<String> = Vec::new();
    for text in overviews {
        let t = text.as_ref().trim();
        if !t.is_empty() && !distinct.iter().any(|d| eq_ignore_case(d, t)) {
            distinct.push(t.to_string());
        }
    }
    distinct.join(" ")
}

/// Collapses whitespace runs to single spaces and trims.
pub fn normalize_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Appends a later batch's entries and applies V1's adjacent-merge rule across the boundary.
pub fn merge_incremental(existing: &mut Vec<TimelineEntry>, new: Vec<TimelineEntry>) {
    existing.extend(new);
    existing.sort_by_key(|e| (e.start_ms, e.end_ms));
    *existing = merge(std::mem::take(existing));
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn dedup_ignore_case(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if !out.iter().any(|o| eq_ignore_case(o, &item)) {
            out.push(item);
        }
    }
    out
}

fn clean_list(items: &[String]) -> Vec<String> {
    dedup_ignore_case(
        items
            .iter()
            .map(|s| normalize_whitespace(s))
            .filter(|s| !s.is_empty()),
    )
}

struct Ctx<'a> {
    frames: &'a [BatchFrame],
    batch_end_ms: Millis,
    min_index: i64,
    max_index: i64,
    min_capture: Option<Millis>,
    max_capture: Option<Millis>,
}

impl<'a> Ctx<'a> {
    fn new(frames: &'a [BatchFrame], batch_end_ms: Millis) -> Self {
        Self {
            frames,
            batch_end_ms,
            min_index: frames.iter().map(|f| f.index as i64).min().unwrap_or(0),
            max_index: frames.iter().map(|f| f.index as i64).max().unwrap_or(0),
            min_capture: frames.iter().map(|f| f.captured_at_ms).min(),
            max_capture: frames.iter().map(|f| f.captured_at_ms).max(),
        }
    }

    fn clamp(&self, index: i32) -> i64 {
        (index as i64).clamp(self.min_index, self.max_index)
    }

    fn exact(&self, index: i64) -> Option<Millis> {
        self.frames
            .iter()
            .find(|f| f.index as i64 == index)
            .map(|f| f.captured_at_ms)
    }

    /// Parses a model-echoed time as UTC; time-only values take the UTC date of the first frame or batch end, whichever lands nearest the batch.
    fn parse_time(&self, value: Option<&str>) -> Option<Millis> {
        let v = value?.trim();
        if v.is_empty() {
            return None;
        }
        if let Ok(dt) = DateTime::parse_from_rfc3339(v) {
            return Some(dt.timestamp_millis());
        }
        if let Ok(dt) = DateTime::parse_from_str(v, "%Y-%m-%d %H:%M:%S%.f%:z") {
            return Some(dt.timestamp_millis());
        }
        for fmt in [
            "%Y-%m-%dT%H:%M:%S%.f",
            "%Y-%m-%d %H:%M:%S%.f",
            "%Y-%m-%dT%H:%M",
            "%Y-%m-%d %H:%M",
        ] {
            if let Ok(n) = NaiveDateTime::parse_from_str(v, fmt) {
                return Some(n.and_utc().timestamp_millis());
            }
        }
        let time = ["%H:%M:%S%.f", "%H:%M"]
            .iter()
            .find_map(|fmt| NaiveTime::parse_from_str(v, fmt).ok())?;
        let lo = self.min_capture.unwrap_or(self.batch_end_ms);
        let hi = self.batch_end_ms.max(self.max_capture.unwrap_or(lo));
        [lo, hi]
            .iter()
            .filter_map(|ms| DateTime::from_timestamp_millis(*ms))
            .map(|d| d.date_naive().and_time(time).and_utc().timestamp_millis())
            .min_by_key(|t| (lo - t).max(t - hi).max(0))
    }
}

fn normalize_category(category: Option<&str>) -> String {
    let trimmed = category.unwrap_or("").trim();
    ALLOWED_CATEGORIES
        .iter()
        .find(|a| eq_ignore_case(a, trimmed))
        .unwrap_or(&"Other")
        .to_string()
}

fn map_task(task: &LlmTask, ctx: &Ctx) -> Option<TimelineEntry> {
    let mut title = normalize_whitespace(task.title.as_deref().unwrap_or(""));
    let details = clean_list(&task.details);
    let apps = clean_list(&task.apps);
    if title.is_empty() {
        title = details.first()?.clone();
    }

    // Indices clamped into the batch, reversed ranges swapped.
    let range = match (task.from_frame, task.to_frame) {
        (None, None) => None,
        (f, t) => {
            let a = ctx.clamp(f.or(t).unwrap_or(0));
            let b = ctx.clamp(t.or(f).unwrap_or(0));
            Some((a.min(b), a.max(b)))
        }
    };
    let mut covered: Vec<&BatchFrame> = match range {
        Some((lo, hi)) => ctx
            .frames
            .iter()
            .filter(|f| (lo..=hi).contains(&(f.index as i64)))
            .collect(),
        None => Vec::new(),
    };
    if let (true, Some((lo, _))) = (covered.is_empty(), range)
        && let Some(f) = ctx
            .frames
            .iter()
            .min_by_key(|f| (f.index as i64 - lo).abs())
    {
        covered.push(f);
    }
    let coverage: Vec<Millis> = covered.iter().map(|f| f.captured_at_ms).collect();

    let apps = if apps.is_empty() {
        dedup_ignore_case(
            covered
                .iter()
                .filter_map(|f| f.app.as_deref())
                .map(normalize_whitespace)
                .filter(|a| !a.is_empty()),
        )
    } else {
        apps
    };

    // A side whose raw index lay outside the batch yields to a parseable time string.
    let out_of_batch = |raw: Option<i32>| raw.is_some_and(|i| ctx.clamp(i) != i as i64);
    let start_frame = range
        .filter(|_| task.from_frame.is_some())
        .and_then(|(lo, _)| ctx.exact(lo));
    let end_frame = range
        .filter(|_| task.to_frame.is_some())
        .and_then(|(_, hi)| ctx.exact(hi));
    let start_time = ctx.parse_time(task.start_time.as_deref());
    let end_time = ctx.parse_time(task.end_time.as_deref());

    let start = if out_of_batch(task.from_frame) {
        start_time.or(start_frame)
    } else {
        start_frame.or(start_time)
    }
    .or_else(|| coverage.iter().copied().min())
    .or_else(|| ctx.frames.first().map(|f| f.captured_at_ms))
    .unwrap_or(ctx.batch_end_ms);

    let end = if out_of_batch(task.to_frame) {
        end_time.or(end_frame)
    } else {
        end_frame.or(end_time)
    }
    .or_else(|| coverage.iter().copied().max().filter(|m| *m >= start))
    .or_else(|| ctx.max_capture.filter(|m| *m >= start))
    .unwrap_or(start)
    .max(start);

    Some(TimelineEntry {
        start_ms: start,
        end_ms: end,
        title,
        category: normalize_category(task.category.as_deref()),
        apps,
        details,
        confidence: task
            .confidence
            .filter(|c| !c.is_nan())
            .map(|c| c.clamp(0.0, 1.0)),
    })
}

fn merge(ordered: Vec<TimelineEntry>) -> Vec<TimelineEntry> {
    let mut merged: Vec<TimelineEntry> = Vec::new();
    for entry in ordered {
        if let Some(last) = merged.last_mut()
            && normalize_whitespace(&last.title).to_lowercase()
                == normalize_whitespace(&entry.title).to_lowercase()
            && entry.start_ms - last.end_ms <= MAX_MERGE_GAP_MS
        {
            last.end_ms = last.end_ms.max(entry.end_ms);
            last.apps = dedup_ignore_case(last.apps.drain(..).chain(entry.apps));
            last.details = dedup_ignore_case(last.details.drain(..).chain(entry.details));
            continue;
        }
        merged.push(entry);
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::types::LlmTask;
    use chrono::{DateTime, Utc};

    /// 2026-09-26T09:00:00+08:00 == 01:00:00Z (V1's `Base`, UTC here).
    fn base() -> Millis {
        DateTime::parse_from_rfc3339("2026-09-26T01:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            .timestamp_millis()
    }
    const MIN: Millis = 60_000;

    fn fr(index: u32, at: Millis) -> BatchFrame {
        BatchFrame {
            index,
            captured_at_ms: at,
            app: None,
        }
    }

    fn fra(index: u32, at: Millis, app: &str) -> BatchFrame {
        BatchFrame {
            index,
            captured_at_ms: at,
            app: Some(app.into()),
        }
    }

    fn task(title: &str, from: Option<i32>, to: Option<i32>) -> LlmTask {
        LlmTask {
            title: Some(title.into()),
            from_frame: from,
            to_frame: to,
            ..Default::default()
        }
    }

    fn summary(tasks: Vec<LlmTask>) -> LlmSummary {
        LlmSummary {
            overview: None,
            tasks,
        }
    }

    fn frames3() -> Vec<BatchFrame> {
        vec![
            fra(0, base(), "Code"),
            fra(1, base() + 5 * MIN, "Code"),
            fra(2, base() + 12 * MIN, "Code"),
        ]
    }

    #[test]
    fn maps_frame_indices_to_capture_timestamps() {
        let mut t = task("Fix login redirect", Some(0), Some(2));
        t.category = Some("Development".into());
        t.details = vec!["Edited auth.ts".into()];
        let e = build(&summary(vec![t]), &frames3(), base() + 13 * MIN);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].start_ms, base());
        assert_eq!(e[0].end_ms, base() + 12 * MIN);
        assert_eq!(e[0].category, "Development");
        assert_eq!(e[0].apps, vec!["Code"]);
    }

    #[test]
    fn merges_consecutive_tasks_with_the_same_title() {
        let frames = vec![
            fr(0, base()),
            fr(1, base() + 4 * MIN),
            fr(2, base() + 8 * MIN),
        ];
        let mut second = task("  write   REPORT ", Some(2), Some(2));
        second.details = vec!["Added Q3 numbers".into()];
        let s = summary(vec![task("Write report", Some(0), Some(1)), second]);
        let e = build(&s, &frames, base() + 9 * MIN);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].start_ms, base());
        assert_eq!(e[0].end_ms, base() + 8 * MIN);
        assert!(e[0].details.contains(&"Added Q3 numbers".to_string()));
    }

    #[test]
    fn does_not_merge_beyond_ten_minute_gap_or_different_title() {
        let frames = vec![
            fr(0, base()),
            fr(1, base() + 20 * MIN),
            fr(2, base() + 21 * MIN),
        ];
        let s = summary(vec![
            task("A", Some(0), Some(0)),
            task("A", Some(1), Some(1)),
            task("B", Some(2), Some(2)),
        ]);
        assert_eq!(build(&s, &frames, base() + 22 * MIN).len(), 3);
    }

    #[test]
    fn normalises_unknown_categories() {
        let mut t = task("Something", Some(0), Some(0));
        t.category = Some("Procrastination".into());
        let mut u = task("Other thing", Some(1), Some(1));
        u.category = Some(" writing ".into());
        let e = build(&summary(vec![t, u]), &frames3(), base() + 13 * MIN);
        assert_eq!(e[0].category, "Other");
        assert_eq!(e[1].category, "Writing");
        assert_eq!(
            build(&summary(vec![task("x", Some(0), Some(0))]), &frames3(), 0)[0].category,
            "Other"
        );
    }

    #[test]
    fn falls_back_to_provided_timestamps_when_frames_are_missing() {
        // V1 input: indices 90..95 are outside the batch, valid times win.
        let mut t = task("Standup", Some(90), Some(95));
        t.category = Some("Meetings".into());
        t.start_time = Some("2026-09-26T10:00:00+08:00".into());
        t.end_time = Some("2026-09-26T10:15:00+08:00".into());
        let e = build(&summary(vec![t]), &frames3(), base() + 13 * MIN);
        assert_eq!(e[0].category, "Meetings");
        assert_eq!(e[0].start_ms, base() + 60 * MIN);
        assert_eq!(e[0].end_ms, base() + 75 * MIN);
    }

    #[test]
    fn falls_back_to_provided_timestamps_when_no_frame_indices() {
        let mut t = task("Standup", None, None);
        t.start_time = Some("2026-09-26T10:00:00+08:00".into());
        t.end_time = Some("2026-09-26T10:15:00+08:00".into());
        let e = build(&summary(vec![t]), &frames3(), base() + 13 * MIN);
        assert_eq!(e[0].start_ms, base() + 60 * MIN);
        assert_eq!(e[0].end_ms, base() + 75 * MIN);
    }

    #[test]
    fn in_range_indices_beat_time_strings_and_clamped_side_uses_its_own_time() {
        let mut t = task("Mixed", Some(1), Some(95));
        t.start_time = Some("01:50".into());
        t.end_time = Some("01:30".into());
        let e = build(&summary(vec![t]), &frames3(), base() + 13 * MIN);
        assert_eq!(e[0].start_ms, base() + 5 * MIN);
        assert_eq!(e[0].end_ms, base() + 30 * MIN);
    }

    #[test]
    fn apps_default_to_distinct_covered_frame_apps_in_order() {
        let frames = vec![
            fra(0, base(), "Code"),
            fra(1, base() + MIN, "Slack"),
            fr(2, base() + 2 * MIN),
            fra(3, base() + 3 * MIN, "code"),
            fra(4, base() + 4 * MIN, "Mail"),
        ];
        let mut explicit = task("Explicit", Some(0), Some(4));
        explicit.apps = vec!["Figma".into()];
        let e = build(
            &summary(vec![task("Defaulted", Some(0), Some(3)), explicit]),
            &frames,
            base() + 5 * MIN,
        );
        let by = |t: &str| e.iter().find(|x| x.title == t).unwrap();
        assert_eq!(by("Defaulted").apps, vec!["Code", "Slack"]);
        assert_eq!(by("Explicit").apps, vec!["Figma"]);
    }

    #[test]
    fn time_only_strings_are_utc_on_the_batch_date_not_local() {
        // A +08:00 machine sees these frames as 09:00 local; the model echoes UTC.
        let mut t = task("Standup", None, None);
        t.start_time = Some("01:10:00".into());
        t.end_time = Some("01:20".into());
        let e = build(&summary(vec![t]), &frames3(), base() + 13 * MIN);
        assert_eq!(e[0].start_ms, base() + 10 * MIN);
        assert_eq!(e[0].end_ms, base() + 20 * MIN);
    }

    #[test]
    fn naive_datetime_strings_are_utc() {
        let mut t = task("Standup", None, None);
        t.start_time = Some("2026-09-26 01:30:00".into());
        t.end_time = Some("2026-09-26T01:45:00".into());
        let e = build(&summary(vec![t]), &frames3(), base() + 13 * MIN);
        assert_eq!(e[0].start_ms, base() + 30 * MIN);
        assert_eq!(e[0].end_ms, base() + 45 * MIN);
    }

    #[test]
    fn unparseable_time_falls_back_to_coverage_then_batch() {
        let mut t = task("Odd", None, Some(1));
        t.start_time = Some("soon".into());
        let e = build(&summary(vec![t]), &frames3(), base() + 13 * MIN);
        assert_eq!(e[0].start_ms, base() + 5 * MIN);
        let no_idx = task("Odd", None, None);
        let e = build(&summary(vec![no_idx]), &frames3(), base() + 13 * MIN);
        assert_eq!(e[0].start_ms, base());
        assert_eq!(e[0].end_ms, base() + 12 * MIN);
        let e = build(&summary(vec![task("Odd", None, None)]), &[], 777);
        assert_eq!((e[0].start_ms, e[0].end_ms), (777, 777));
    }

    #[test]
    fn skips_tasks_without_title_or_details() {
        let blank = LlmTask {
            title: Some("   ".into()),
            ..Default::default()
        };
        let e = build(
            &summary(vec![blank, task("Real task", Some(0), Some(0))]),
            &frames3(),
            base(),
        );
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].title, "Real task");
    }

    #[test]
    fn title_falls_back_to_first_detail_and_lists_are_deduped() {
        let t = LlmTask {
            details: vec!["  Read  docs ".into(), "read docs".into(), " ".into()],
            apps: vec!["Code".into(), "code".into()],
            from_frame: Some(0),
            to_frame: Some(0),
            ..Default::default()
        };
        let e = build(&summary(vec![t]), &frames3(), base());
        assert_eq!(e[0].title, "Read docs");
        assert_eq!(e[0].details, vec!["Read docs"]);
        assert_eq!(e[0].apps, vec!["Code"]);
    }

    #[test]
    fn end_is_never_before_start() {
        let frames = vec![fr(0, base() + 30 * MIN), fr(1, base() + 31 * MIN)];
        let e = build(
            &summary(vec![task("Odd ordering", Some(1), Some(0))]),
            &frames,
            base(),
        );
        assert!(e[0].end_ms >= e[0].start_ms);
        // reversed indices are swapped into a forward range
        assert_eq!(e[0].start_ms, base() + 30 * MIN);
        assert_eq!(e[0].end_ms, base() + 31 * MIN);
    }

    #[test]
    fn indices_beyond_the_batch_are_clamped_not_dropped() {
        let frames = vec![
            fr(10, base()),
            fr(11, base() + 4 * MIN),
            fr(12, base() + 8 * MIN),
        ];
        let s = summary(vec![
            task("Too high", Some(11), Some(95)),
            task("Too low", Some(-3), Some(10)),
            task("Way off", Some(90), Some(95)),
        ]);
        let e = build(&s, &frames, base() + 9 * MIN);
        assert_eq!(e.len(), 3);
        let by = |t: &str| e.iter().find(|x| x.title == t).unwrap();
        assert_eq!(by("Too high").start_ms, base() + 4 * MIN);
        assert_eq!(by("Too high").end_ms, base() + 8 * MIN);
        assert_eq!(by("Too low").start_ms, base());
        assert_eq!(by("Way off").start_ms, base() + 8 * MIN);
        assert_eq!(by("Way off").end_ms, base() + 8 * MIN);
    }

    #[test]
    fn confidence_is_clamped() {
        let mut t = task("C", Some(0), Some(0));
        t.confidence = Some(1.7);
        let mut u = task("D", Some(1), Some(1));
        u.confidence = Some(f64::NAN);
        let e = build(&summary(vec![t, u]), &frames3(), base());
        assert_eq!(e[0].confidence, Some(1.0));
        assert_eq!(e[1].confidence, None);
    }

    #[test]
    fn output_is_sorted_by_start_then_end() {
        let s = summary(vec![
            task("Late", Some(2), Some(2)),
            task("Early", Some(0), Some(0)),
        ]);
        let e = build(&s, &frames3(), base());
        assert_eq!(e[0].title, "Early");
    }

    #[test]
    fn combines_overviews_without_duplicates() {
        assert_eq!(
            combine_overviews(["First part.", "Second part.", " first part. "]),
            "First part. Second part."
        );
        assert_eq!(combine_overviews(["", "  "]), "");
    }

    #[test]
    fn normalize_whitespace_collapses_and_trims() {
        assert_eq!(normalize_whitespace("  a \t b\n c "), "a b c");
    }

    #[test]
    fn merge_incremental_joins_a_task_continuing_across_batches() {
        let b1 = vec![fr(0, base()), fr(1, base() + 4 * MIN)];
        let b2 = vec![fr(2, base() + 8 * MIN), fr(3, base() + 12 * MIN)];
        let mut tl = build(
            &summary(vec![task("Write report", Some(0), Some(1))]),
            &b1,
            base() + 5 * MIN,
        );
        let mut t = task("write report", Some(2), Some(3));
        t.details = vec!["More".into()];
        t.apps = vec!["Docs".into()];
        let second = build(&summary(vec![t]), &b2, base() + 13 * MIN);
        merge_incremental(&mut tl, second);
        assert_eq!(tl.len(), 1);
        assert_eq!((tl[0].start_ms, tl[0].end_ms), (base(), base() + 12 * MIN));
        assert_eq!(tl[0].details, vec!["More"]);
        assert_eq!(tl[0].apps, vec!["Docs"]);
        // a distinct later task stays separate
        let far = build(&summary(vec![task("Other", Some(0), Some(0))]), &b1, 0);
        merge_incremental(&mut tl, far);
        assert_eq!(tl.len(), 2);
        assert_eq!(tl[0].title, "Other");
    }
}
