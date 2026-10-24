//! `worklens browser-host`: the native-messaging host a browser starts for
//! the WorkLens extension. It reads the extension's frames on stdin,
//! answers `hello` on stdout and relays focus/blur messages to the running
//! app over `$XDG_RUNTIME_DIR/worklens/events.sock`, buffering up to 1,000
//! while the app is absent and retrying every 5 s. It never launches the app
//! and exits when stdin closes. Unix only (see `main.rs`).
//!
//! stdout is the native-messaging channel: everything else goes to stderr,
//! and never a token, a URL query or a frame's content.

mod browser;
mod host;
pub mod install;

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use clap::Args;
use worklens_core::browser_protocol::{self, FrameError, read_native_frame};

use crate::import_v1::Failure;
use host::{Connector, Host, HostConfig, HostError};

/// A stalled app must not freeze the host for long.
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Args)]
pub struct BrowserHost {
    /// Browser name to report (default: the parent process's name).
    #[arg(long)]
    browser: Option<String>,
    /// Reconnect interval in milliseconds (spec: every 5 s; tests only);
    /// values below 1 are raised to 1.
    #[arg(long, hide = true, default_value_t = 5000)]
    retry_ms: u64,
    /// What the browser passes (Chromium: the extension origin; Firefox: the
    /// manifest path and the extension id). Ignored.
    #[arg(hide = true, num_args = 0.., trailing_var_arg = true, allow_hyphen_values = true)]
    _browser_args: Vec<OsString>,
}

/// Connects to the app's socket under `$XDG_RUNTIME_DIR`. std has no connect
/// timeout for Unix sockets, so a same-user process that binds the path and
/// never accepts (full backlog) could stall the host in `connect`; the socket
/// directory is 0700, which keeps that to the user's own processes.
struct SocketConnector {
    path: Option<PathBuf>,
}

impl Connector for SocketConnector {
    type Stream = UnixStream;

    fn connect(&mut self) -> io::Result<UnixStream> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set"))?;
        let stream = UnixStream::connect(path)?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        Ok(stream)
    }
}

pub fn run(args: BrowserHost) -> Result<(), Failure> {
    let browser = browser::detect(args.browser.as_deref(), browser::parent_comm().as_deref());
    let path = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| browser_protocol::socket_path(std::path::Path::new(&d)));
    if path.is_none() {
        eprintln!("worklens browser-host: XDG_RUNTIME_DIR is not set; events stay buffered");
    }
    serve(
        io::stdin(),
        io::stdout(),
        SocketConnector { path },
        HostConfig {
            browser,
            host_version: env!("CARGO_PKG_VERSION").to_owned(),
            capacity: host::BUFFER_CAPACITY,
            max_bytes: host::BUFFER_MAX_BYTES,
        },
        retry_interval(args.retry_ms),
    )
    .map_err(|e| Failure {
        code: 1,
        message: e.to_string(),
    })
}

/// The reconnect interval for `--retry-ms`.
fn retry_interval(ms: u64) -> Duration {
    Duration::from_millis(ms.max(1))
}

/// A frame read by the reader thread, or the end of the stream.
enum Input {
    Frame(Vec<u8>),
    Bad(usize),
    End,
}

/// The host loop over any stdin/stdout/connector. A reader thread turns
/// blocking reads into messages; the loop waits at most `retry` for one and
/// calls [`Host::tick`] on every timeout, so the app is retried while the
/// browser is quiet. Returns when stdin closes.
fn serve<R, W, C>(
    mut stdin: R,
    stdout: W,
    connector: C,
    cfg: HostConfig,
    retry: Duration,
) -> Result<(), HostError>
where
    R: Read + Send + 'static,
    W: Write,
    C: Connector,
{
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let input = match read_native_frame(&mut stdin) {
                Ok(Some(frame)) => Input::Frame(frame),
                Err(FrameError::TooLarge(n)) => Input::Bad(n),
                Ok(None) | Err(FrameError::Io(_) | FrameError::Truncated) => Input::End,
            };
            let end = matches!(input, Input::End);
            if tx.send(input).is_err() || end {
                break;
            }
        }
    });
    let mut host = Host::new(stdout, connector, cfg);
    host.tick();
    // The app is retried every `retry` however busy the browser is: the
    // deadline moves only when a retry runs, never because a frame arrived.
    let mut next_retry = Instant::now() + retry;
    loop {
        let input = rx.recv_timeout(next_retry.saturating_duration_since(Instant::now()));
        if Instant::now() >= next_retry {
            host.tick();
            next_retry = Instant::now() + retry;
        }
        let result = match input {
            Ok(Input::Frame(frame)) => host.handle_frame(&frame),
            Ok(Input::Bad(len)) => host.handle_oversize(len),
            Ok(Input::End) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => Ok(()),
        };
        match result {
            Ok(()) => {}
            Err(e @ HostError::BadFrame(_)) => eprintln!("worklens browser-host: {e}"),
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::mpsc::Receiver;

    use worklens_core::browser_protocol::{IpcMessage, MAX_FRAME, write_native_frame};

    use super::host::fakes::FakeConnector;
    use super::*;

    fn cfg() -> HostConfig {
        HostConfig {
            browser: "zen".into(),
            host_version: "1.0.0".into(),
            capacity: host::BUFFER_CAPACITY,
            max_bytes: host::BUFFER_MAX_BYTES,
        }
    }

    fn focus(n: i64) -> Vec<u8> {
        format!(r#"{{"type":"focus","profile":"W","token":"t","url":null,"title":null,"ts":{n}}}"#)
            .into_bytes()
    }

    fn ts_list(app: &FakeConnector) -> Vec<i64> {
        app.messages()
            .iter()
            .filter_map(|m| match m {
                IpcMessage::Focus(f) => Some(f.ts),
                _ => None,
            })
            .collect()
    }

    /// A stdin that yields what a test thread sends, then ends.
    struct ChannelReader {
        rx: Receiver<Vec<u8>>,
        pending: Cursor<Vec<u8>>,
    }

    impl Read for ChannelReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            loop {
                let n = self.pending.read(buf)?;
                if n > 0 {
                    return Ok(n);
                }
                match self.rx.recv() {
                    Ok(chunk) => self.pending = Cursor::new(chunk),
                    Err(_) => return Ok(0),
                }
            }
        }
    }

    #[test]
    fn reconnects_on_schedule_while_frames_arrive_faster_than_the_interval() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up_at_attempt = Some(3);
        let (tx, rx) = mpsc::channel();
        let feeder = std::thread::spawn(move || {
            for n in 1..=15 {
                let mut chunk = Vec::new();
                write_native_frame(&mut chunk, &focus(n)).unwrap();
                tx.send(chunk).unwrap();
                std::thread::sleep(Duration::from_millis(4));
            }
        });
        let stdin = ChannelReader {
            rx,
            pending: Cursor::new(Vec::new()),
        };
        serve(
            stdin,
            Vec::new(),
            app.clone(),
            cfg(),
            Duration::from_millis(20),
        )
        .unwrap();
        feeder.join().unwrap();
        assert!(app.0.borrow().connects >= 3);
        assert!(matches!(app.messages()[0], IpcMessage::HostHello { .. }));
        assert_eq!(ts_list(&app), (1..=15).collect::<Vec<_>>());
    }

    #[test]
    fn an_oversize_frame_is_skipped_and_the_next_one_is_forwarded() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up = true;
        let mut stdin = Vec::new();
        stdin.extend_from_slice(&u32::try_from(MAX_FRAME + 1).unwrap().to_ne_bytes());
        stdin.extend(std::iter::repeat_n(b'a', MAX_FRAME + 1));
        write_native_frame(&mut stdin, &focus(5)).unwrap();
        serve(
            Cursor::new(stdin),
            Vec::new(),
            app.clone(),
            cfg(),
            Duration::from_secs(60),
        )
        .unwrap();
        assert_eq!(ts_list(&app), [5]);
    }

    #[test]
    fn retry_ms_is_clamped_to_at_least_one_millisecond() {
        assert_eq!(retry_interval(0), Duration::from_millis(1));
        assert_eq!(retry_interval(5000), Duration::from_secs(5));
    }
}
