//! Deterministic anonymiser for fixture days (plan D10).
//!
//! No RNG: every output word is chosen by hashing `(seed, field kind, input)`
//! with SHA-256 into an embedded neutral word list, so the same input maps to
//! the same output everywhere in a run and across runs with the same seed.

use crate::fixtures::{
    FixtureDay, FixtureEvent, FixtureFrame, FixtureProject, FixtureSession, FixtureTask,
};
use sha2::{Digest, Sha256};

const WORDS: &str = include_str!("words.txt");

/// Categories kept verbatim; anything else becomes `Other`. Covers the V1 /
/// pass-1 vocabulary (Development, Meetings, Communication, Research, Writing,
/// Design, Admin, Support, Learning, Other) plus the generic names synthetic
/// fixtures use.
const CATEGORIES: [&str; 14] = [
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
    "Work",
    "Meeting",
    "Coding",
    "Break",
];

/// Model-id prefixes of public providers; other model names are replaced.
const PUBLIC_MODEL_PREFIXES: [&str; 12] = [
    "openai/",
    "anthropic/",
    "google/",
    "meta-llama/",
    "mistralai/",
    "deepseek/",
    "qwen/",
    "x-ai/",
    "cohere/",
    "microsoft/",
    "nvidia/",
    "amazon/",
];

/// Replaces names, titles and URLs with fake words; numbers, timestamps,
/// counts and ordering are untouched.
#[derive(Debug, Clone, Copy)]
pub struct Anonymiser {
    seed: u64,
}

/// Successive 2-byte chunks of `sha256(seed || kind || 0x00 || input)`,
/// rehashing the previous digest when the bytes run out.
struct WordStream<'a> {
    words: Vec<&'a str>,
    digest: [u8; 32],
    pos: usize,
}

impl<'a> WordStream<'a> {
    fn new(words: Vec<&'a str>, seed: u64, kind: &str, input: &str) -> Self {
        let mut h = Sha256::new();
        h.update(seed.to_le_bytes());
        h.update(kind.as_bytes());
        h.update([0u8]);
        h.update(input.as_bytes());
        Self {
            words,
            digest: h.finalize().into(),
            pos: 0,
        }
    }

    fn next_word(&mut self) -> &'a str {
        if self.pos + 2 > self.digest.len() {
            self.digest = Sha256::digest(self.digest).into();
            self.pos = 0;
        }
        let n = u16::from_be_bytes([self.digest[self.pos], self.digest[self.pos + 1]]);
        self.pos += 2;
        // The list is a non-empty embedded file (checked by a test).
        self.words[usize::from(n) % self.words.len()]
    }
}

/// Words of `s`: alphanumeric runs, so punctuation is dropped.
fn word_count(s: &str) -> usize {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .count()
}

impl Anonymiser {
    pub fn new(seed: u64) -> Self {
        Self { seed }
    }

    fn stream(&self, kind: &str, input: &str) -> WordStream<'static> {
        WordStream::new(WORDS.lines().collect(), self.seed, kind, input)
    }

    /// Free text: the same number of fake words, punctuation dropped.
    pub fn text(&self, s: &str) -> String {
        let mut stream = self.stream("text", s);
        (0..word_count(s))
            .map(|_| stream.next_word())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Application or process name: `app-<word>`. Empty stays empty.
    pub fn app(&self, s: &str) -> String {
        if s.is_empty() {
            return String::new();
        }
        format!("app-{}", self.stream("app", s).next_word())
    }

    /// Browser profile name: `profile-<word>`. Empty stays empty.
    fn profile(&self, s: &str) -> String {
        if s.is_empty() {
            return String::new();
        }
        format!("profile-{}", self.stream("profile", s).next_word())
    }

    /// URL: `https://<word>.example/` plus one fake word per non-empty path
    /// segment; query and fragment are dropped. Empty stays empty.
    pub fn url(&self, s: &str) -> String {
        if s.is_empty() {
            return String::new();
        }
        let rest = s.split_once("://").map_or(s, |(_, r)| r);
        let rest = rest.split(['?', '#']).next().unwrap_or("");
        let depth = rest
            .split('/')
            .skip(1)
            .filter(|seg| !seg.is_empty())
            .count();
        let mut stream = self.stream("url", s);
        let host = stream.next_word();
        let path: Vec<&str> = (0..depth).map(|_| stream.next_word()).collect();
        format!("https://{host}.example/{}", path.join("/"))
    }

    /// Model name: kept only when it is lowercase `[a-z0-9./:_-]` and starts
    /// with a public provider prefix; otherwise `model-<word>`.
    pub fn model(&self, s: &str) -> String {
        let plain = s
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "./:_-".contains(c));
        if plain && PUBLIC_MODEL_PREFIXES.iter().any(|p| s.starts_with(p)) {
            return s.to_string();
        }
        format!("model-{}", self.stream("model", s).next_word())
    }

    /// Allow-listed categories are kept; everything else becomes `Other`.
    pub fn category(&self, s: &str) -> String {
        if CATEGORIES.contains(&s) { s } else { "Other" }.to_string()
    }

    fn opt_text(&self, s: &Option<String>) -> Option<String> {
        s.as_deref().map(|v| self.text(v))
    }

    /// Anonymise a whole day.
    pub fn day(&self, d: &FixtureDay) -> FixtureDay {
        FixtureDay {
            schema: d.schema,
            day: d.day.clone(),
            tz_offset_minutes: d.tz_offset_minutes,
            sessions: d
                .sessions
                .iter()
                .map(|s| FixtureSession {
                    model: s.model.as_deref().map(|m| self.model(m)),
                    overview: self.opt_text(&s.overview),
                    ..s.clone()
                })
                .collect(),
            frames: d
                .frames
                .iter()
                .map(|f| FixtureFrame {
                    app: self.app(&f.app),
                    window: self.text(&f.window),
                    ..f.clone()
                })
                .collect(),
            tasks: d
                .tasks
                .iter()
                .map(|t| FixtureTask {
                    title: self.text(&t.title),
                    category: self.category(&t.category),
                    apps: t.apps.iter().map(|a| self.app(a)).collect(),
                    details: t.details.iter().map(|x| self.text(x)).collect(),
                    ..t.clone()
                })
                .collect(),
            events: d
                .events
                .iter()
                .map(|e| FixtureEvent {
                    app_id: e.app_id.as_deref().map(|a| self.app(a)),
                    title: self.opt_text(&e.title),
                    url: e.url.as_deref().map(|u| self.url(u)),
                    profile: e.profile.as_deref().map(|p| self.profile(p)),
                    ..e.clone()
                })
                .collect(),
            projects: d
                .projects
                .iter()
                .map(|p| FixtureProject {
                    name: self.text(&p.name),
                    ..p.clone()
                })
                .collect(),
            yesterday_ref: self.opt_text(&d.yesterday_ref),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Vec<&'static str> {
        include_str!("words.txt").lines().collect()
    }

    #[test]
    fn word_list_is_neutral_lowercase_and_unique() {
        let w = words();
        assert!(w.len() >= 256);
        assert!(
            w.iter()
                .all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_lowercase()))
        );
        let mut s = w.clone();
        s.sort_unstable();
        s.dedup();
        assert_eq!(s.len(), w.len());
    }

    #[test]
    fn free_text_keeps_word_count_and_drops_punctuation() {
        let a = Anonymiser::new(1);
        let out = a.text("Hello, World! Fix   bug #42 (urgent)");
        let list = words();
        assert_eq!(out.split(' ').count(), 6);
        assert!(out.split(' ').all(|w| list.contains(&w)), "{out}");
        assert_eq!(a.text(""), "");
        assert_eq!(a.text("???"), "");
        assert_eq!(a.text("same words"), a.text("same words"));
    }

    #[test]
    fn long_text_uses_rehashing_and_still_matches_word_count() {
        let a = Anonymiser::new(1);
        let input = vec!["w"; 40].join(" ");
        assert_eq!(a.text(&input).split(' ').count(), 40);
    }

    #[test]
    fn app_names_become_app_word() {
        let a = Anonymiser::new(1);
        let out = a.app("Code.exe");
        assert!(
            out.starts_with("app-") && words().contains(&&out[4..]),
            "{out}"
        );
        assert_eq!(a.app("Code.exe"), out);
        assert_eq!(a.app(""), "");
    }

    #[test]
    fn urls_keep_path_depth_and_drop_query_and_fragment() {
        let a = Anonymiser::new(1);
        let out = a.url("https://jira.acme.com/browse/PROJ-1/?x=1#top");
        let rest = out.strip_prefix("https://").unwrap();
        let (host, path) = rest.split_once(".example/").unwrap();
        assert!(words().contains(&host));
        assert_eq!(path.split('/').count(), 2, "{out}");
        assert!(!out.contains(['?', '#']));
        assert_eq!(a.url("http://x.org"), a.url("http://x.org"));
        let bare = a.url("https://x.org/");
        assert!(
            bare.starts_with("https://") && bare.ends_with(".example/"),
            "{bare}"
        );
        assert_eq!(a.url(""), "");
    }

    #[test]
    fn categories_use_the_allow_list() {
        let a = Anonymiser::new(1);
        for c in [
            "Work",
            "Meeting",
            "Communication",
            "Research",
            "Writing",
            "Design",
            "Coding",
            "Admin",
            "Break",
            "Other",
            // V1 / pass-1 vocabulary
            "Development",
            "Meetings",
            "Support",
            "Learning",
        ] {
            assert_eq!(a.category(c), c);
        }
        assert_eq!(a.category("Acme Billing"), "Other");
        assert_eq!(a.category("work"), "Other");
    }

    #[test]
    fn models_are_kept_only_for_public_provider_ids() {
        let a = Anonymiser::new(1);
        assert_eq!(
            a.model("google/gemini-2.5-flash"),
            "google/gemini-2.5-flash"
        );
        for bad in [
            "acme-internal-llm",
            "Google/Gemini",
            "google/gemini flash",
            "gpt-x",
            "worklens canary never commit",
        ] {
            let out = a.model(bad);
            assert!(
                out.starts_with("model-") && words().contains(&&out[6..]),
                "{bad} -> {out}"
            );
            assert_eq!(a.model(bad), out);
        }
    }

    #[test]
    fn different_kinds_hash_differently() {
        let a = Anonymiser::new(1);
        assert_ne!(a.text("x"), a.app("x").trim_start_matches("app-"));
    }
}
