//! Redaction of log lines: nothing sensitive reaches the file even when a
//! call site logs it by mistake.

use regex::Regex;
use std::io::Write;
use std::sync::OnceLock;
use tracing_subscriber::fmt::MakeWriter;

const MARK: &str = "[redacted]";

/// Field names whose value is never written.
const SECRET_FIELDS: &str = "token|pair_token|api_key|apikey|key|secret|password|passphrase|authorization|bearer|frame_key|title|window_title|jpeg|image|frame|bytes";

fn field_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // `"token":"value"`, also inside nested `fields` objects.
        Regex::new(&format!(
            r#"(?i)("(?:{SECRET_FIELDS})"\s*:\s*)(?:"(?:[^"\\]|\\.)*"|[0-9A-Za-z_\-\.]+)"#
        ))
        .unwrap_or_else(|_| unreachable_regex())
    })
}

fn hex_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // 64+ hex digits (a SHA-256 or a 32-byte token) bounded by non-hex.
        Regex::new(r"(?i)[0-9a-f]{64,}").unwrap_or_else(|_| unreachable_regex())
    })
}

fn url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Everything from `?` to the end of the URL token (a fragment goes too).
        Regex::new(r#"(?i)(\b[a-z][a-z0-9+.\-]*://[^\s"'\\?#]*)[?#][^\s"'\\]*"#)
            .unwrap_or_else(|_| unreachable_regex())
    })
}

fn bearer_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\bsk-[A-Za-z0-9_\-]{8,}").unwrap_or_else(|_| unreachable_regex())
    })
}

/// The patterns are literals checked by the tests; a failure to compile one
/// is a build bug, and an empty regex is the safe fallback (it matches
/// nothing useful but never panics a logger).
fn unreachable_regex() -> Regex {
    Regex::new("$^").unwrap_or_else(|_| unreachable_regex())
}

/// Returns `text` without secret fields, token-like hex, key-like strings or
/// URL query strings.
pub(crate) fn redact(text: &str) -> String {
    let t = field_re().replace_all(text, format!("${{1}}\"{MARK}\"").as_str());
    let t = url_re().replace_all(&t, "${1}");
    let t = hex_re().replace_all(&t, MARK);
    bearer_re().replace_all(&t, MARK).into_owned()
}

/// A [`MakeWriter`] whose writers hold one event's bytes and write the
/// redacted text to `inner` when dropped (the fmt layer writes one event per
/// writer).
#[derive(Clone)]
pub(crate) struct RedactingWriter<W>(pub(crate) W);

pub(crate) struct EventWriter<W: Write> {
    buf: Vec<u8>,
    inner: W,
}

impl<W: Write> Write for EventWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<W: Write> Drop for EventWriter<W> {
    fn drop(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&self.buf);
        let _ = self.inner.write_all(redact(&text).as_bytes());
        let _ = self.inner.flush();
    }
}

impl<'a, W> MakeWriter<'a> for RedactingWriter<W>
where
    W: Write + Clone + 'static,
{
    type Writer = EventWriter<W>;

    fn make_writer(&'a self) -> Self::Writer {
        EventWriter {
            buf: Vec::new(),
            inner: self.0.clone(),
        }
    }
}
