//! `worklens browser-host`: the native-messaging host a browser starts for
//! the WorkLens extension. It reads the extension's frames on stdin,
//! answers `hello` on stdout and relays focus/blur messages to the running
//! app over `<run dir>/worklens/events.sock`, buffering up to 1,000
//! while the app is absent and retrying every 5 s. After every (re)connect
//! it asks the extension to `resync`, and it forwards the app's `resync`.
//! It notices the app closing the connection (a reader thread per
//! connection) and reconnects on the next retry, or at once when a write
//! fails. It never launches the app and exits when stdin closes. Unix only
//! (see `main.rs`).
//!
//! stdout is the native-messaging channel: everything else goes to stderr,
//! and never a token, a URL query or a frame's content.

mod browser;
mod host;
pub mod install;

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use clap::Args;
use worklens_core::browser_protocol::{self, FrameError, read_ipc_frame, read_native_frame};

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

/// Connects to the app's socket in the run directory (`worklens_core::paths`). std has no connect
/// timeout for Unix sockets, so a same-user process that binds the path and
/// never accepts (full backlog) could stall the host in `connect`; the socket
/// directory is 0700, which keeps that to the user's own processes.
struct SocketConnector {
    path: Option<PathBuf>,
}

impl Connector for SocketConnector {
    type Stream = UnixStream;
    type Reader = UnixStream;

    fn connect(&mut self) -> io::Result<(UnixStream, UnixStream)> {
        let path = self.path.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no run directory (HOME is not set)",
            )
        })?;
        let stream = UnixStream::connect(path)?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let reader = stream.try_clone()?;
        Ok((stream, reader))
    }

    /// Shuts the socket down so the connection's reader thread ends too.
    fn close(&mut self, stream: UnixStream) {
        let _ = stream.shutdown(Shutdown::Both);
    }
}

pub fn run(args: BrowserHost) -> Result<(), Failure> {
    // `ps` runs only without `--browser`: it is a process start the host
    // otherwise does not need before it reads stdin.
    let named = args.browser.as_deref().filter(|b| !b.trim().is_empty());
    let parent = if named.is_none() {
        browser::parent_comm()
    } else {
        None
    };
    let browser = browser::detect(named, parent.as_deref());
    let path = worklens_core::paths::run_dir().map(|d| browser_protocol::socket_path(&d));
    if path.is_none() {
        eprintln!("worklens browser-host: HOME is not set; events stay buffered");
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

/// What the reader threads deliver to the loop.
enum Input {
    /// A frame from the browser (stdin).
    Frame(Vec<u8>),
    /// A browser frame over the size limit, skipped.
    Bad(usize),
    /// stdin ended: the browser is gone.
    End,
    /// A frame from the app on connection `.0`.
    App(u64, Vec<u8>),
    /// The app's connection `.0` ended.
    AppClosed(u64),
}

/// Reads the app side of connection `generation` until it ends.
fn spawn_app_reader<R: Read + Send + 'static>(
    generation: u64,
    mut reader: R,
    tx: mpsc::Sender<Input>,
) {
    std::thread::spawn(move || {
        loop {
            let input = match read_ipc_frame(&mut reader) {
                Ok(Some(frame)) => Input::App(generation, frame),
                // Skipped; the next frame still reads.
                Err(FrameError::TooLarge(_)) => continue,
                Ok(None) | Err(FrameError::Io(_) | FrameError::Truncated) => {
                    Input::AppClosed(generation)
                }
            };
            let end = matches!(input, Input::AppClosed(_));
            if tx.send(input).is_err() || end {
                break;
            }
        }
    });
}

/// The host loop over any stdin/stdout/connector. Reader threads turn
/// blocking reads (stdin, and the app side of each connection) into
/// messages; the loop waits at most `retry` for one and calls
/// [`Host::tick`] on every timeout, so the app is retried while the browser
/// is quiet. Returns when stdin closes.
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
    let app_tx = tx.clone();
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
    let mut result = host.tick();
    // The app is retried every `retry` however busy the browser is: the
    // deadline moves only when a retry runs, never because a frame arrived.
    let mut next_retry = Instant::now() + retry;
    loop {
        // Any call may have opened a connection: read its app side.
        if let Some((generation, reader)) = host.take_app_reader() {
            spawn_app_reader(generation, reader, app_tx.clone());
        }
        match result {
            Ok(()) => {}
            Err(e @ HostError::BadFrame(_)) => eprintln!("worklens browser-host: {e}"),
            Err(e) => return Err(e),
        }
        let input = rx.recv_timeout(next_retry.saturating_duration_since(Instant::now()));
        if Instant::now() >= next_retry {
            next_retry = Instant::now() + retry;
            host.tick()?;
            if let Some((generation, reader)) = host.take_app_reader() {
                spawn_app_reader(generation, reader, app_tx.clone());
            }
        }
        result = match input {
            Ok(Input::Frame(frame)) => host.handle_frame(&frame),
            Ok(Input::Bad(len)) => host.handle_oversize(len),
            Ok(Input::App(generation, frame)) => host.handle_app_frame(generation, &frame),
            Ok(Input::AppClosed(generation)) => {
                host.app_closed(generation);
                Ok(())
            }
            Ok(Input::End) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => Ok(()),
        };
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

    /// The native frames written to the extension.
    fn ext_frames(out: &[u8]) -> Vec<String> {
        let mut r = Cursor::new(out.to_vec());
        let mut v = Vec::new();
        while let Some(b) = read_native_frame(&mut r).unwrap() {
            v.push(String::from_utf8(b).unwrap());
        }
        v
    }

    fn ipc(body: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        worklens_core::browser_protocol::write_ipc_frame(&mut v, body).unwrap();
        v
    }

    #[test]
    fn an_app_resync_read_on_the_connection_reaches_the_extension() {
        let app = FakeConnector::default();
        let (to_host, from_app) = mpsc::channel();
        {
            let mut a = app.0.borrow_mut();
            a.up = true;
            a.readers.push_back(from_app);
        }
        let (stdin_tx, stdin_rx) = mpsc::channel::<Vec<u8>>();
        let feeder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            to_host.send(ipc(br#"{"type":"resync"}"#)).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            drop(stdin_tx);
            to_host
        });
        let mut out = Vec::new();
        serve(
            ChannelReader {
                rx: stdin_rx,
                pending: Cursor::new(Vec::new()),
            },
            &mut out,
            app.clone(),
            cfg(),
            Duration::from_secs(60),
        )
        .unwrap();
        drop(feeder.join().unwrap());
        assert_eq!(
            ext_frames(&out),
            [r#"{"type":"resync"}"#, r#"{"type":"resync"}"#],
            "one on connect, one forwarded from the app"
        );
    }

    #[test]
    fn the_app_closing_is_noticed_and_the_next_retry_reconnects_without_browser_events() {
        let app = FakeConnector::default();
        let (to_host, from_app) = mpsc::channel::<Vec<u8>>();
        {
            let mut a = app.0.borrow_mut();
            a.up = true;
            a.readers.push_back(from_app);
        }
        let (stdin_tx, stdin_rx) = mpsc::channel::<Vec<u8>>();
        let feeder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            drop(to_host); // the app quit: its side of the socket ends
            std::thread::sleep(Duration::from_millis(200));
            drop(stdin_tx);
        });
        let mut out = Vec::new();
        serve(
            ChannelReader {
                rx: stdin_rx,
                pending: Cursor::new(Vec::new()),
            },
            &mut out,
            app.clone(),
            cfg(),
            Duration::from_millis(20),
        )
        .unwrap();
        feeder.join().unwrap();
        assert_eq!(app.0.borrow().connects, 2);
        assert_eq!(app.0.borrow().closed, [1]);
        let hellos = app
            .messages()
            .iter()
            .filter(|m| matches!(m, IpcMessage::HostHello { .. }))
            .count();
        assert_eq!(hellos, 2);
        assert_eq!(ext_frames(&out).len(), 2, "a resync per connection");
    }

    #[test]
    fn retry_ms_is_clamped_to_at_least_one_millisecond() {
        assert_eq!(retry_interval(0), Duration::from_millis(1));
        assert_eq!(retry_interval(5000), Duration::from_secs(5));
    }
}
