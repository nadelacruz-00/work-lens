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

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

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
    /// Reconnect interval in milliseconds (spec: every 5 s; tests only).
    #[arg(long, hide = true, default_value_t = 5000)]
    retry_ms: u64,
    /// What the browser passes (Chromium: the extension origin; Firefox: the
    /// manifest path and the extension id). Ignored.
    #[arg(hide = true, num_args = 0.., trailing_var_arg = true, allow_hyphen_values = true)]
    _browser_args: Vec<OsString>,
}

/// Connects to the app's socket under `$XDG_RUNTIME_DIR`.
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
        },
        Duration::from_millis(args.retry_ms),
    )
    .map_err(|e| Failure {
        code: 1,
        message: e.to_string(),
    })
}

/// A frame read by the reader thread, or the end of the stream.
enum Input {
    Frame(Vec<u8>),
    Bad(FrameError),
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
                Ok(None) | Err(FrameError::Io(_) | FrameError::Truncated) => Input::End,
                Err(e) => Input::Bad(e),
            };
            let end = matches!(input, Input::End);
            if tx.send(input).is_err() || end {
                break;
            }
        }
    });
    let mut host = Host::new(stdout, connector, cfg);
    host.tick();
    loop {
        let result = match rx.recv_timeout(retry) {
            Ok(Input::Frame(frame)) => host.handle_frame(&frame),
            Ok(Input::Bad(err)) => host.handle_frame_error(&err),
            Ok(Input::End) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {
                host.tick();
                Ok(())
            }
        };
        match result {
            Ok(()) => {}
            Err(e @ HostError::BadFrame(_)) => eprintln!("worklens browser-host: {e}"),
            Err(e) => return Err(e),
        }
    }
}
