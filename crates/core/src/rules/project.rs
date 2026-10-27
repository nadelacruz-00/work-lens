//! Project mapping rules: user-written url/title/app patterns -> project id.
//!
//! Patterns are 1..=1024 bytes. Substring and glob matching are
//! case-insensitive via `str::to_lowercase()` (Unicode-aware, not full case
//! folding). Regex rules run on the linear-time `regex` crate with a 1 MiB
//! compiled-size limit; `(?i)` is prepended unless the pattern already starts
//! with an inline flag group (e.g. `(?s)`), in which case the user's flags win.

use regex::{Regex, RegexBuilder};

use crate::store::{Store, StoreError};

pub const MAX_PATTERN_BYTES: usize = 1024;
const REGEX_SIZE_LIMIT: usize = 1 << 20;

#[derive(Debug, thiserror::Error)]
pub enum RuleError {
    #[error("pattern is empty")]
    Empty,
    #[error("pattern is longer than {MAX_PATTERN_BYTES} bytes")]
    TooLong,
    #[error("invalid regex: {0}")]
    InvalidRegex(String),
    #[error("unknown rule kind or mode: {0}")]
    Unknown(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    Url,
    Title,
    App,
}

impl RuleKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Url => "url",
            Self::Title => "title",
            Self::App => "app",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "url" => Some(Self::Url),
            "title" => Some(Self::Title),
            "app" => Some(Self::App),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleMode {
    Substring,
    Glob,
    Regex,
}

impl RuleMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Substring => "substring",
            Self::Glob => "glob",
            Self::Regex => "regex",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "substring" => Some(Self::Substring),
            "glob" => Some(Self::Glob),
            "regex" => Some(Self::Regex),
            _ => None,
        }
    }
}

/// Event source vocabulary (matches the events `source` column).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Shell,
    Browser,
    Manual,
    Git,
}

/// The fields of an event that rules look at.
#[derive(Debug, Clone, Copy)]
pub struct EventFacts<'a> {
    pub source: Source,
    pub app_id: Option<&'a str>,
    pub title: Option<&'a str>,
    pub url: Option<&'a str>,
}

#[derive(Debug, Clone)]
enum Matcher {
    Substring(String),
    Glob(Vec<char>),
    Regex(Regex),
}

#[derive(Debug, Clone)]
pub struct CompiledRule {
    /// Row id; 0 for a rule that has not been stored.
    pub id: i64,
    /// Target project; 0 for a rule that has not been stored.
    pub project_id: i64,
    pub kind: RuleKind,
    matcher: Matcher,
}

/// Namespace for [`Rule::compile`].
pub struct Rule;

fn starts_with_flags(p: &str) -> bool {
    let Some(rest) = p.strip_prefix("(?") else {
        return false;
    };
    let flags: String = rest
        .chars()
        .take_while(|c| !matches!(c, ')' | ':'))
        .collect();
    rest.len() > flags.len()
        && !flags.is_empty()
        && flags
            .chars()
            .all(|c| matches!(c, 'i' | 'm' | 's' | 'u' | 'U' | 'x' | 'R' | '-'))
}

impl Rule {
    pub fn compile(
        pattern: &str,
        kind: RuleKind,
        mode: RuleMode,
    ) -> Result<CompiledRule, RuleError> {
        if pattern.is_empty() {
            return Err(RuleError::Empty);
        }
        if pattern.len() > MAX_PATTERN_BYTES {
            return Err(RuleError::TooLong);
        }
        let matcher = match mode {
            RuleMode::Substring => Matcher::Substring(pattern.to_lowercase()),
            RuleMode::Glob => Matcher::Glob(pattern.to_lowercase().chars().collect()),
            RuleMode::Regex => {
                let src = if starts_with_flags(pattern) {
                    pattern.to_owned()
                } else {
                    format!("(?i){pattern}")
                };
                let re = RegexBuilder::new(&src)
                    .size_limit(REGEX_SIZE_LIMIT)
                    .build()
                    .map_err(|e| RuleError::InvalidRegex(e.to_string()))?;
                Matcher::Regex(re)
            }
        };
        Ok(CompiledRule {
            id: 0,
            project_id: 0,
            kind,
            matcher,
        })
    }
}

/// Anchored glob match: `*` any run (including empty), `?` one char.
fn glob_match(pat: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pat.len() && (pat[p] == '?' || (pat[p] != '*' && pat[p] == text[t])) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((sp, st)) = star {
            p = sp + 1;
            t = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    pat[p..].iter().all(|c| *c == '*')
}

fn strip_scheme(url: &str) -> &str {
    match url.find("://") {
        Some(i)
            if url[..i]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) =>
        {
            &url[i + 3..]
        }
        _ => url,
    }
}

impl CompiledRule {
    fn matches(&self, text: &str) -> bool {
        match &self.matcher {
            Matcher::Substring(needle) => {
                let hay = if self.kind == RuleKind::Url {
                    strip_scheme(text)
                } else {
                    text
                };
                hay.to_lowercase().contains(needle.as_str())
            }
            Matcher::Glob(pat) => {
                let chars: Vec<char> = text.to_lowercase().chars().collect();
                glob_match(pat, &chars)
            }
            Matcher::Regex(re) => re.is_match(text),
        }
    }
}

/// Browser events: url, title, app; other sources: title, app. Within a kind
/// the lowest rule id wins.
pub fn resolve_project(rules: &[CompiledRule], facts: &EventFacts<'_>) -> Option<i64> {
    let order: &[RuleKind] = if facts.source == Source::Browser {
        &[RuleKind::Url, RuleKind::Title, RuleKind::App]
    } else {
        &[RuleKind::Title, RuleKind::App]
    };
    for kind in order {
        let text = match kind {
            RuleKind::Url => facts.url,
            RuleKind::Title => facts.title,
            RuleKind::App => facts.app_id,
        };
        let Some(text) = text else { continue };
        let hit = rules
            .iter()
            .filter(|r| r.kind == *kind && r.matches(text))
            .min_by_key(|r| r.id);
        if let Some(r) = hit {
            return Some(r.project_id);
        }
    }
    None
}

/// Every project, ordered by id.
pub fn list_projects(store: &Store) -> Result<Vec<crate::eod::model::Project>, StoreError> {
    let mut stmt = store
        .conn()
        .prepare("SELECT id, name FROM projects ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok(crate::eod::model::Project {
            id: r.get(0)?,
            name: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Stores a project named `name` and returns its id.
pub fn insert_project(store: &Store, name: &str) -> Result<i64, StoreError> {
    store
        .conn()
        .execute("INSERT INTO projects(name) VALUES (?1)", [name])?;
    Ok(store.conn().last_insert_rowid())
}

/// Validate and store a rule; invalid patterns are never stored.
pub fn insert_rule(
    store: &Store,
    pattern: &str,
    kind: RuleKind,
    mode: RuleMode,
    project_id: i64,
) -> Result<i64, RuleError> {
    Rule::compile(pattern, kind, mode)?;
    store
        .conn()
        .execute(
            "INSERT INTO rules(pattern, kind, mode, project_id) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![pattern, kind.as_str(), mode.as_str(), project_id],
        )
        .map_err(StoreError::from)?;
    Ok(store.conn().last_insert_rowid())
}

/// All stored rules, compiled, ordered by id. Rules that no longer compile are
/// skipped with a warning that never includes the pattern text.
pub fn list_rules(store: &Store) -> Result<Vec<CompiledRule>, StoreError> {
    let mut stmt = store
        .conn()
        .prepare("SELECT id, pattern, kind, mode, project_id FROM rules ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, pattern, kind, mode, project_id) = row?;
        let compiled = match (RuleKind::parse(&kind), RuleMode::parse(&mode)) {
            (Some(k), Some(m)) => Rule::compile(&pattern, k, m).ok(),
            _ => None,
        };
        match compiled {
            Some(mut c) => {
                c.id = id;
                c.project_id = project_id;
                out.push(c);
            }
            None => tracing::warn!(rule_id = id, "skipping invalid rule"),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(p: &str, k: RuleKind, m: RuleMode, id: i64, proj: i64) -> CompiledRule {
        let mut r = Rule::compile(p, k, m).unwrap();
        r.id = id;
        r.project_id = proj;
        r
    }

    fn facts<'a>(
        source: Source,
        app: Option<&'a str>,
        title: Option<&'a str>,
        url: Option<&'a str>,
    ) -> EventFacts<'a> {
        EventFacts {
            source,
            app_id: app,
            title,
            url,
        }
    }

    #[test]
    fn url_host_match_beats_title_substring() {
        let rules = [
            rule("billing", RuleKind::Title, RuleMode::Substring, 1, 10),
            rule(
                "tracker.example.com",
                RuleKind::Url,
                RuleMode::Substring,
                2,
                20,
            ),
        ];
        let f = facts(
            Source::Browser,
            None,
            Some("Billing dashboard"),
            Some("https://Tracker.Example.com/board"),
        );
        assert_eq!(resolve_project(&rules, &f), Some(20));
        let shell = facts(Source::Shell, None, Some("Billing dashboard"), None);
        assert_eq!(resolve_project(&rules, &shell), Some(10));
    }

    #[test]
    fn url_substring_ignores_scheme_and_app_is_last() {
        let rules = [
            rule("https", RuleKind::Url, RuleMode::Substring, 1, 1),
            rule("term", RuleKind::App, RuleMode::Substring, 2, 2),
        ];
        let f = facts(
            Source::Browser,
            Some("Terminal"),
            None,
            Some("https://a.test/"),
        );
        assert_eq!(resolve_project(&rules, &f), Some(2));
    }

    #[test]
    fn lowest_id_wins_within_kind() {
        let rules = [
            rule("alpha", RuleKind::Title, RuleMode::Substring, 7, 70),
            rule("alp", RuleKind::Title, RuleMode::Substring, 3, 30),
        ];
        let f = facts(Source::Shell, None, Some("alpha"), None);
        assert_eq!(resolve_project(&rules, &f), Some(30));
    }

    #[test]
    fn glob_is_anchored_and_case_insensitive() {
        let r = rule("*.example.com/app*", RuleKind::Url, RuleMode::Glob, 1, 1);
        assert!(r.matches("https://X.Example.com/app/1"));
        assert!(!r.matches("https://x.example.com/other"));
        let g = rule("a?c", RuleKind::Title, RuleMode::Glob, 1, 1);
        assert!(g.matches("ABC"));
        assert!(!g.matches("xabcx"));
        assert!(!g.matches("ac"));
        let s = rule("**a*b*", RuleKind::Title, RuleMode::Glob, 1, 1);
        assert!(s.matches("xxaxxb") && !s.matches("xxbxxa"));
    }

    #[test]
    fn regex_rules_and_flag_handling() {
        let r = rule(r"^proj-\d+$", RuleKind::Title, RuleMode::Regex, 1, 1);
        assert!(r.matches("PROJ-42"));
        let cs = rule(r"(?-i)Proj", RuleKind::Title, RuleMode::Regex, 1, 1);
        assert!(cs.matches("Proj") && !cs.matches("proj"));
    }

    #[test]
    fn invalid_regex_message_surfaces() {
        let e = Rule::compile("(unclosed", RuleKind::Title, RuleMode::Regex).unwrap_err();
        let RuleError::InvalidRegex(msg) = &e else {
            panic!("wrong error: {e:?}");
        };
        assert!(msg.contains("unclosed group"), "{msg}");
        assert!(e.to_string().contains("unclosed group"));
    }

    #[test]
    fn regex_size_limit_rejects_blowup() {
        let e = Rule::compile(r"(\w{100}){100}", RuleKind::Title, RuleMode::Regex).unwrap_err();
        assert!(matches!(e, RuleError::InvalidRegex(_)));
    }

    #[test]
    fn pattern_length_limits() {
        let ok = "a".repeat(1024);
        assert!(Rule::compile(&ok, RuleKind::App, RuleMode::Substring).is_ok());
        let long = "a".repeat(1025);
        assert!(matches!(
            Rule::compile(&long, RuleKind::App, RuleMode::Substring),
            Err(RuleError::TooLong)
        ));
        assert!(matches!(
            Rule::compile("", RuleKind::App, RuleMode::Glob),
            Err(RuleError::Empty)
        ));
    }

    #[test]
    fn unicode_title_matches_case_insensitively() {
        let r = rule(
            "überblick – café",
            RuleKind::Title,
            RuleMode::Substring,
            1,
            5,
        );
        let f = facts(Source::Shell, None, Some("Überblick – Café"), None);
        assert_eq!(resolve_project(&[r], &f), Some(5));
    }

    fn store_with_project() -> (Store, i64) {
        let s = Store::open_in_memory().unwrap();
        s.conn()
            .execute("INSERT INTO projects(name) VALUES ('Demo')", [])
            .unwrap();
        let id = s.conn().last_insert_rowid();
        (s, id)
    }

    #[test]
    fn projects_insert_and_list_by_id() {
        let s = Store::open_in_memory().unwrap();
        assert!(list_projects(&s).unwrap().is_empty());
        let a = insert_project(&s, "Client A").unwrap();
        let b = insert_project(&s, "Project B").unwrap();
        let names: Vec<(i64, String)> = list_projects(&s)
            .unwrap()
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect();
        assert_eq!(names, vec![(a, "Client A".into()), (b, "Project B".into())]);
    }

    #[test]
    fn insert_and_list_roundtrip_and_reject_invalid() {
        let (s, p) = store_with_project();
        let a = insert_rule(&s, "demo", RuleKind::Title, RuleMode::Substring, p).unwrap();
        let b = insert_rule(&s, "x*", RuleKind::App, RuleMode::Glob, p).unwrap();
        assert!(a < b);
        assert!(matches!(
            insert_rule(&s, "(", RuleKind::Url, RuleMode::Regex, p),
            Err(RuleError::InvalidRegex(_))
        ));
        let n: i64 = s
            .conn()
            .query_row("SELECT count(*) FROM rules", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 2);
        let rules = list_rules(&s).unwrap();
        assert_eq!(rules.iter().map(|r| r.id).collect::<Vec<_>>(), vec![a, b]);
        assert!(rules.iter().all(|r| r.project_id == p));
    }

    #[test]
    fn list_rules_skips_invalid_stored_rule() {
        let (s, p) = store_with_project();
        s.conn()
            .execute(
                "INSERT INTO rules(pattern, kind, mode, project_id) VALUES ('(', 'title', 'regex', ?1)",
                [p],
            )
            .unwrap();
        insert_rule(&s, "ok", RuleKind::Title, RuleMode::Substring, p).unwrap();
        assert_eq!(list_rules(&s).unwrap().len(), 1);
    }

    #[test]
    fn insert_rule_unknown_project_is_store_error() {
        let s = Store::open_in_memory().unwrap();
        assert!(matches!(
            insert_rule(&s, "a", RuleKind::App, RuleMode::Substring, 999),
            Err(RuleError::Store(_))
        ));
    }
}
