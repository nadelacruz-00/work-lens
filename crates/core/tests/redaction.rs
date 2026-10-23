//! Logs never contain secrets: `Secret` prints `[redacted]` under both `?` and `%`.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;
use worklens_core::secret::Secret;

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

struct BufferWriter(Buffer);

impl Write for BufferWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Buffer {
    type Writer = BufferWriter;
    fn make_writer(&'a self) -> BufferWriter {
        BufferWriter(self.clone())
    }
}

#[test]
fn secrets_never_reach_json_logs() {
    let buffer = Buffer::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .without_time()
        .with_writer(buffer.clone())
        .finish();
    let api_key = Secret::new("sk-or-v1-supersecret".to_string());
    let frame_key = Secret::new([0xABu8; 32]);

    tracing::subscriber::with_default(subscriber, || {
        tracing::warn!(api_key = ?api_key, "debug formatted");
        tracing::warn!(api_key = %api_key, frame_key = ?frame_key, "display formatted");
    });

    let out = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    assert!(!out.contains("sk-or-v1-supersecret"), "leaked: {out}");
    // Debug form of the raw key bytes, were the wrapper bypassed.
    assert!(!out.contains("171, 171"), "leaked frame key bytes: {out}");
    assert!(!out.contains("[171"), "leaked frame key bytes: {out}");
    assert!(out.contains("[redacted]"), "no marker: {out}");
    assert_eq!(out.matches("[redacted]").count(), 3);
}
