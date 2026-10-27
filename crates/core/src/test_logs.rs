//! Log capture for tests that assert on `tracing` output.

use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Captures what this thread logs while it is alive.
///
/// `tracing` caches each callsite's interest when the callsite is first hit.
/// While exactly one dispatcher exists in the process, that registration
/// asks only the registering thread's default: a parallel test's thread
/// without a subscriber caches "never" for a callsite this capture is about
/// to hit, and the capture sees nothing. A second dispatcher kept alive for
/// the capture's lifetime makes every registration ask all live
/// dispatchers (this one included), and creating it rebuilds every cached
/// interest.
pub(crate) struct LogCapture {
    buf: Buf,
    _guard: tracing::subscriber::DefaultGuard,
    _keep_all_dispatchers_asked: tracing::Dispatch,
}

impl LogCapture {
    pub(crate) fn start() -> Self {
        let buf = Buf::default();
        let writer = buf.clone();
        let guard = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .without_time()
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish(),
        );
        let keep = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        tracing::callsite::rebuild_interest_cache();
        Self {
            buf,
            _guard: guard,
            _keep_all_dispatchers_asked: keep,
        }
    }

    /// Everything logged so far.
    pub(crate) fn text(&self) -> String {
        let bytes = self
            .buf
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Logs `f` writes on this thread.
pub(crate) fn logs_of(f: impl FnOnce()) -> String {
    let capture = LogCapture::start();
    f();
    capture.text()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe() {
        tracing::warn!("log-capture probe");
    }

    #[test]
    fn a_callsite_first_hit_on_another_thread_still_reaches_the_capture() {
        let capture = LogCapture::start();
        // Another test's thread, without a subscriber of its own, is the
        // first to reach this callsite while the capture is live.
        std::thread::spawn(probe).join().expect("other thread");
        probe();
        assert!(
            capture.text().contains("log-capture probe"),
            "{:?}",
            capture.text()
        );
    }
}
