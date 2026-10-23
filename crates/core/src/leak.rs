//! Leak guard for committed fixtures (plan D10).
//!
//! `fixtures/denylist.txt` stores `sha256:<hex>` digests of normalised strings
//! instead of names. This stops casual reading only: a name that someone
//! already guesses can be confirmed by hashing it, so the digests are not
//! secret. [`Denylist::scan`] hashes every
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

fn digest(normalised: &str) -> [u8; 32] {
    Sha256::digest(normalised.as_bytes()).into()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Why a phrase cannot become a denylist entry.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EntryError {
    /// The phrase has no word characters.
    #[error("phrase has no words to hash")]
    Empty,
    /// The phrase is longer than the scanner can match.
    #[error(
        "phrase has {words} words; shorten it to at most {MAX_WORDS} words or add several shorter entries"
    )]
    TooLong { words: usize },
}

/// The `sha256:<hex>` line for a phrase, as stored in `denylist.txt`.
///
/// The phrase goes through the same tokeniser as scanned text, so an entry
/// matches exactly the text that yields the same words.
pub fn entry_for(phrase: &str) -> Result<String, EntryError> {
    let toks = tokens(phrase);
    match toks.len() {
        0 => Err(EntryError::Empty),
        n if n > MAX_WORDS => Err(EntryError::TooLong { words: n }),
        _ => Ok(format!("sha256:{}", to_hex(&digest(&toks.join(" "))))),
    }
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

/// Decode `%XX` escapes; malformed sequences are left as they are.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match decoded {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const JOINERS: [char; 3] = ['.', '-', '_'];

/// Split a line into lowercase word tokens after percent-decoding. Dots,
/// hyphens and underscores stay inside a token so hosts survive
/// (`jira.acme.example`); they are trimmed from token ends so sentence
/// punctuation does not stick. `@` separates tokens (`jane@acme.com`).
fn tokens(line: &str) -> Vec<String> {
    percent_decode(line)
        .split(|c: char| !(c.is_alphanumeric() || JOINERS.contains(&c)))
        .map(|t| t.trim_matches(|c| JOINERS.contains(&c)))
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Every phrase worth checking in one line: word n-grams up to [`MAX_WORDS`],
/// each parent domain of a dotted token (`a.b.c` → `b.c`), and, for tokens
/// joined by `.`, `-` or `_`, n-grams over their parts (`acme-corp` → `acme corp`).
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
        let parts: Vec<&str> = toks[start]
            .split(|c| JOINERS.contains(&c))
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() > 1 {
            for from in 0..parts.len() {
                for len in 1..=MAX_WORDS.min(parts.len() - from) {
                    out.push(parts[from..from + len].join(" "));
                }
            }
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
        let text: String = phrases
            .iter()
            .map(|p| entry_for(p).unwrap() + "\n")
            .collect();
        Denylist::parse(&text).unwrap()
    }

    #[test]
    fn entry_is_sha256_of_the_normalised_phrase() {
        assert_eq!(
            entry_for(" Acme  Corp ").unwrap(),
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
        let text = format!(
            "# clients\n\n{}\n  {}  \n",
            entry_for("a").unwrap(),
            entry_for("b").unwrap()
        );
        assert_eq!(Denylist::parse(&text).unwrap().len(), 2);
    }

    #[test]
    fn parse_rejects_a_plaintext_line_with_its_line_number() {
        let text = format!("{}\nAcme Corp\n", entry_for("a").unwrap());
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
    fn scan_finds_names_next_to_punctuation() {
        assert_eq!(
            list(&["Mel & Irene"])
                .scan("Weekly call with Mel & Irene")
                .len(),
            1
        );
        assert_eq!(
            list(&["Acme Inc."])
                .scan("Invoice for Acme Inc. sent")
                .len(),
            1
        );
        assert_eq!(list(&["O'Brien"]).scan("Notes from O'Brien").len(), 1);
    }

    #[test]
    fn scan_finds_names_inside_hosts_emails_and_identifiers() {
        let acme = list(&["acme"]);
        assert_eq!(acme.scan("https://acme.atlassian.net/x").len(), 1);
        assert_eq!(acme.scan("jane@acme.com").len(), 1);
        assert_eq!(acme.scan("acme-prod deploy").len(), 1);
        assert_eq!(list(&["acme corp"]).scan("acme-corp repo").len(), 1);
        assert_eq!(list(&["jane doe"]).scan("jane.doe@example.org").len(), 1);
    }

    #[test]
    fn scan_percent_decodes_before_matching() {
        let hits = list(&["hola mexico"]).scan("https://x.example/?q=Hola%20Mexico");
        assert_eq!(hits.len(), 1);
        assert!(list(&["acme"]).scan("100%zz and %2").is_empty());
    }

    #[test]
    fn entry_for_rejects_empty_and_too_long_phrases() {
        assert!(entry_for("   ").is_err());
        assert!(entry_for("&").is_err());
        let err = entry_for("one two three four five").unwrap_err();
        assert!(err.to_string().contains("at most 4 words"), "{err}");
        assert!(entry_for("one two three four").is_ok());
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
