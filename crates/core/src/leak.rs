//! Leak guard for committed fixtures (plan D10).
//!
//! `fixtures/denylist.txt` must not itself reveal client names, so it stores
//! `sha256:<hex>` digests of normalised strings. [`Denylist::scan`] hashes every
//! word n-gram (up to [`MAX_WORDS`] words) and every host suffix found in a text
//! and reports the ones that match.

use sha2::{Digest, Sha256};
use std::collections::HashSet;

/// Longest phrase, in words, that a denylist entry may contain.
pub const MAX_WORDS: usize = 4;

/// A parse error, with the 1-based line number it occurred on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("denylist line {line}: {reason}")]
pub struct ParseError {
    pub line: usize,
    pub reason: String,
}

/// A denylisted phrase found in scanned text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// 1-based line in the scanned text.
    pub line: usize,
    /// The normalised phrase whose digest is denylisted.
    pub phrase: String,
}

/// A set of digests of forbidden phrases.
#[derive(Debug, Default, Clone)]
pub struct Denylist {
    digests: HashSet<[u8; 32]>,
}

/// Lowercase, trim and collapse internal whitespace to single spaces.
pub fn normalise(s: &str) -> String {
    s.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn digest(normalised: &str) -> [u8; 32] {
    Sha256::digest(normalised.as_bytes()).into()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The `sha256:<hex>` line for a phrase, as stored in `denylist.txt`.
pub fn entry_for(phrase: &str) -> String {
    format!("sha256:{}", to_hex(&digest(&normalise(phrase))))
}

fn parse_hex32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Split a line into lowercase word tokens. Dots, hyphens and underscores stay
/// inside a token so hosts survive (`jira.acme.example`); they are trimmed from
/// token ends so sentence punctuation does not stick.
fn tokens(line: &str) -> Vec<String> {
    line.split(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .map(|t| t.trim_matches(|c| matches!(c, '.' | '-' | '_')))
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Every phrase worth checking in one line: word n-grams up to [`MAX_WORDS`]
/// and, for dotted tokens, each parent domain (`a.b.c` → `b.c`).
fn candidates(line: &str) -> Vec<String> {
    let toks = tokens(line);
    let mut out = Vec::new();
    for start in 0..toks.len() {
        for len in 1..=MAX_WORDS.min(toks.len() - start) {
            out.push(toks[start..start + len].join(" "));
        }
        // Parent domains with at least two labels; a bare TLD is never a match.
        let mut rest = toks[start].as_str();
        while let Some((_, parent)) = rest.split_once('.') {
            if parent.contains('.') {
                out.push(parent.to_string());
            }
            rest = parent;
        }
    }
    out
}

impl Denylist {
    /// Parse `denylist.txt`: `sha256:<64 hex>` per line, `#` comments, blank lines.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let mut digests = HashSet::new();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let digest = line
                .strip_prefix("sha256:")
                .and_then(parse_hex32)
                .ok_or_else(|| ParseError {
                    line: i + 1,
                    reason: "expected `sha256:` followed by 64 hex digits; store digests, never names (`worklens denylist-hash`)".into(),
                })?;
            digests.insert(digest);
        }
        Ok(Self { digests })
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.digests.len()
    }

    /// True when the list has no entries.
    pub fn is_empty(&self) -> bool {
        self.digests.is_empty()
    }

    /// Every denylisted phrase that occurs in `text`.
    pub fn scan(&self, text: &str) -> Vec<Hit> {
        let mut hits = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let mut seen = HashSet::new();
            for phrase in candidates(line) {
                if self.digests.contains(&digest(&phrase)) && seen.insert(phrase.clone()) {
                    hits.push(Hit {
                        line: i + 1,
                        phrase,
                    });
                }
            }
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(phrases: &[&str]) -> Denylist {
        let text: String = phrases.iter().map(|p| entry_for(p) + "\n").collect();
        Denylist::parse(&text).unwrap()
    }

    #[test]
    fn normalise_lowercases_trims_and_collapses_whitespace() {
        assert_eq!(normalise("  Acme \t  CORP\n"), "acme corp");
    }

    #[test]
    fn entry_is_sha256_of_the_normalised_phrase() {
        assert_eq!(
            entry_for(" Acme  Corp "),
            format!("sha256:{}", hex_sha256("acme corp"))
        );
    }

    fn hex_sha256(s: &str) -> String {
        Sha256::digest(s.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn parse_skips_comments_and_blank_lines() {
        let text = format!("# clients\n\n{}\n  {}  \n", entry_for("a"), entry_for("b"));
        assert_eq!(Denylist::parse(&text).unwrap().len(), 2);
    }

    #[test]
    fn parse_rejects_a_plaintext_line_with_its_line_number() {
        let text = format!("{}\nAcme Corp\n", entry_for("a"));
        let err = Denylist::parse(&text).unwrap_err();
        assert_eq!(err.line, 2);
    }

    #[test]
    fn parse_rejects_short_digest() {
        assert!(Denylist::parse("sha256:abc\n").is_err());
    }

    #[test]
    fn scan_finds_a_two_word_name_case_and_spacing_insensitively() {
        let hits = list(&["Acme Corp"]).scan("ok line\nMeeting with ACME   corp, then lunch\n");
        assert_eq!(
            hits,
            vec![Hit {
                line: 2,
                phrase: "acme corp".into()
            }]
        );
    }

    #[test]
    fn scan_finds_a_host_inside_a_url() {
        let hits = list(&["intranet.acme.example"])
            .scan(r#"{"url":"https://intranet.acme.example/wiki?q=1"}"#);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].phrase, "intranet.acme.example");
    }

    #[test]
    fn scan_finds_a_denylisted_parent_domain_of_a_subdomain() {
        let hits = list(&["acme.example"]).scan("visited jira.acme.example today");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].phrase, "acme.example");
    }

    #[test]
    fn scan_ignores_partial_word_matches() {
        assert!(list(&["acme"]).scan("Acmeville and acmes").is_empty());
    }

    #[test]
    fn scan_of_clean_text_is_empty() {
        assert!(
            list(&["Acme Corp"])
                .scan("Northwind Traders weekly sync")
                .is_empty()
        );
    }
}
