//! App-side listener for the browser host (`worklens browser-host`).
//!
//! The host (spawned by the browser) connects to
//! `<runtime_dir>/worklens/events.sock` and sends length-prefixed frames
//! ([`worklens_core::browser_protocol`], 4-byte big-endian length + JSON):
//! first `hostHello`, then `focus`/`blur`. [`IpcListener::incoming`] yields
//! every connection's messages as [`HostMessage`]s, each carrying that
//! connection's `hostHello` info.
//!
//! A connection that sends anything before `hostHello`, a second
//! `hostHello`, a `hostHello` with another protocol, a malformed frame, or a
//! frame whose announced length exceeds [`MAX_FRAME`] is closed; the others
//! are unaffected. The announced length is checked before any body is read,
//! so a peer cannot make us allocate more than 1 MiB.
//!
//! # For S6: `HostMessage` -> `pairing::ExtensionMessage`
//!
//! `browser` = `Some(host.browser.clone())`; for `BrowserEvent::Focus(f)`:
//! `kind = BrowserKind::Focus`, `url = f.url`, `title = f.title`,
//! `ts_ms = f.ts`; for `Blur(b)`: `kind = BrowserKind::Blur`, `url` and
//! `title` `None`, `ts_ms = b.ts`. `profile` = the message's `profile`
//! (drop the message when `None`); `token` = `PairingToken::parse` of the
//! message's token (drop when `None` or malformed). The listener validates
//! neither tokens nor profiles.
//!
//! Must be called inside a tokio runtime. Unix only.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinSet};
use worklens_core::browser_protocol::{Blur, Focus, IpcMessage, MAX_FRAME, PROTOCOL, socket_path};

use crate::types::BoxStream;

/// Messages buffered between the connections and the consumer; a slow
/// consumer back-pressures the sockets instead of growing memory.
const QUEUE: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    /// Another instance is accepting on the socket.
    #[error("another WorkLens instance is listening")]
    AlreadyRunning,
    /// The socket directory (or the file at the socket path) is not ours to
    /// use: a symlink, owned by someone else, or not a directory/socket.
    #[error("unsafe socket directory: {0}")]
    UnsafeDir(String),
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
}

/// What the host said about itself in `hostHello`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostInfo {
    pub host_version: String,
    pub protocol: u32,
    pub browser: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserEvent {
    Focus(Focus),
    Blur(Blur),
}

/// One focus/blur with the connection's `hostHello` attribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostMessage {
    pub host: HostInfo,
    pub event: BrowserEvent,
}

struct ReceiverStream(mpsc::Receiver<HostMessage>);

impl futures_core::Stream for ReceiverStream {
    type Item = HostMessage;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<HostMessage>> {
        self.0.poll_recv(cx)
    }
}

pub struct IpcListener {
    path: PathBuf,
    rx: Mutex<Option<mpsc::Receiver<HostMessage>>>,
    accept: AbortHandle,
}

impl IpcListener {
    /// Prepares `<runtime_dir>/worklens` (0700), replaces a stale socket,
    /// binds `events.sock` (0600) and starts accepting.
    ///
    /// The directory must not be a symlink and must be owned like
    /// `runtime_dir` (the user's); a looser mode is tightened. An existing
    /// socket that accepts a connection means [`IpcError::AlreadyRunning`];
    /// one that refuses is unlinked. Other file types at the path are
    /// refused, never removed.
    pub fn bind(runtime_dir: &Path) -> Result<Self, IpcError> {
        let dir = prepare_dir(runtime_dir)?;
        let path = socket_path(runtime_dir);
        debug_assert_eq!(path.parent(), Some(dir.as_path()));
        clear_stale(&path)?;
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let (tx, rx) = mpsc::channel(QUEUE);
        let accept = tokio::spawn(accept_loop(listener, tx)).abort_handle();
        Ok(Self {
            path,
            rx: Mutex::new(Some(rx)),
            accept,
        })
    }

    /// Messages from every connection.
    ///
    /// Single consumer: the first call returns the stream; later calls
    /// return a stream that ends immediately.
    pub fn incoming(&self) -> BoxStream<'static, HostMessage> {
        let rx = self
            .rx
            .lock()
            .map(|mut g| g.take())
            .unwrap_or_default()
            .unwrap_or_else(|| mpsc::channel(1).1);
        Box::pin(ReceiverStream(rx))
    }
}

impl Drop for IpcListener {
    fn drop(&mut self) {
        // Aborting the accept task drops its connection tasks too.
        self.accept.abort();
        let _ = fs::remove_file(&self.path);
    }
}

fn prepare_dir(runtime_dir: &Path) -> Result<PathBuf, IpcError> {
    let ours = fs::metadata(runtime_dir)?.uid();
    let dir = runtime_dir.join("worklens");
    match fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(IpcError::UnsafeDir("it is a symlink".into()));
            }
            if !meta.is_dir() {
                return Err(IpcError::UnsafeDir("it is not a directory".into()));
            }
            if meta.uid() != ours {
                return Err(IpcError::UnsafeDir("it is owned by another user".into()));
            }
            if meta.permissions().mode() & 0o077 != 0 {
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
        }
        Err(e) => return Err(e.into()),
    }
    Ok(dir)
}

fn clear_stale(path: &Path) -> Result<(), IpcError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if !meta.file_type().is_socket() {
        return Err(IpcError::UnsafeDir(
            "the socket path holds something that is not a socket".into(),
        ));
    }
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_) => Err(IpcError::AlreadyRunning),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
            ) =>
        {
            fs::remove_file(path)?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

async fn accept_loop(listener: UnixListener, tx: mpsc::Sender<HostMessage>) {
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    conns.spawn(connection(stream, tx.clone()));
                }
                // fd exhaustion and the like: keep serving the others.
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
            },
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    }
}

/// Reads one frame; `None` ends the connection (EOF, truncation, oversize).
/// The length is checked before the body is read; the body grows only as
/// bytes actually arrive.
async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Option<Vec<u8>> {
    let mut header = [0u8; 4];
    r.read_exact(&mut header).await.ok()?;
    let len = u32::from_be_bytes(header) as usize;
    if len > MAX_FRAME {
        return None;
    }
    let mut body = Vec::new();
    let got = r.take(len as u64).read_to_end(&mut body).await.ok()?;
    (got == len).then_some(body)
}

async fn connection(mut stream: UnixStream, tx: mpsc::Sender<HostMessage>) {
    let mut host: Option<HostInfo> = None;
    while let Some(body) = read_frame(&mut stream).await {
        let Ok(msg) = serde_json::from_slice::<IpcMessage>(&body) else {
            return;
        };
        match (msg, &host) {
            (
                IpcMessage::HostHello {
                    host_version,
                    protocol,
                    browser,
                },
                None,
            ) if protocol == PROTOCOL => {
                host = Some(HostInfo {
                    host_version,
                    protocol,
                    browser,
                });
            }
            (IpcMessage::Focus(f), Some(h)) => {
                if send(&tx, h, BrowserEvent::Focus(f)).await.is_err() {
                    return;
                }
            }
            (IpcMessage::Blur(b), Some(h)) => {
                if send(&tx, h, BrowserEvent::Blur(b)).await.is_err() {
                    return;
                }
            }
            // Anything before hostHello, a second hostHello, a foreign
            // protocol.
            _ => return,
        }
    }
}

async fn send(
    tx: &mpsc::Sender<HostMessage>,
    host: &HostInfo,
    event: BrowserEvent,
) -> Result<(), ()> {
    tx.send(HostMessage {
        host: host.clone(),
        event,
    })
    .await
    .map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;
    use tokio::time::timeout;
    use worklens_core::browser_protocol::{
        IpcMessage, MAX_FRAME, PROTOCOL, WireToken, socket_path, write_ipc_frame,
    };

    const T: Duration = Duration::from_secs(5);

    async fn next(s: &mut BoxStream<'static, HostMessage>) -> HostMessage {
        timeout(T, std::future::poll_fn(|cx| s.as_mut().poll_next(cx)))
            .await
            .expect("timed out")
            .expect("stream ended")
    }

    fn frame(msg: &IpcMessage) -> Vec<u8> {
        raw_frame(&serde_json::to_vec(msg).unwrap())
    }

    fn raw_frame(body: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        write_ipc_frame(&mut v, body).unwrap();
        v
    }

    fn hello(browser: &str) -> IpcMessage {
        IpcMessage::HostHello {
            host_version: "0.1.0".into(),
            protocol: PROTOCOL,
            browser: browser.into(),
        }
    }

    fn blur(profile: &str, ts: i64) -> IpcMessage {
        IpcMessage::Blur(Blur {
            profile: Some(profile.into()),
            token: Some(WireToken::new("tok")),
            ts,
        })
    }

    fn focus(profile: &str, ts: i64) -> IpcMessage {
        IpcMessage::Focus(Focus {
            profile: Some(profile.into()),
            token: None,
            url: Some("https://a.test/x".into()),
            title: Some("T".into()),
            ts,
        })
    }

    async fn connect(dir: &Path) -> UnixStream {
        UnixStream::connect(socket_path(dir)).await.unwrap()
    }

    /// True when the peer closed the connection (EOF or reset) in time.
    async fn closed(s: &mut UnixStream) -> bool {
        let mut b = [0u8; 8];
        matches!(timeout(T, s.read(&mut b)).await, Ok(Ok(0) | Err(_)))
    }

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[tokio::test]
    async fn bind_creates_the_directory_0700_and_the_socket_0600() {
        let rt = tempfile::tempdir().unwrap();
        let _l = IpcListener::bind(rt.path()).unwrap();
        assert_eq!(mode(&rt.path().join("worklens")), 0o700);
        assert_eq!(mode(&socket_path(rt.path())), 0o600);
    }

    #[tokio::test]
    async fn bind_tightens_a_looser_directory_we_own() {
        let rt = tempfile::tempdir().unwrap();
        let dir = rt.path().join("worklens");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _l = IpcListener::bind(rt.path()).unwrap();
        assert_eq!(mode(&dir), 0o700);
    }

    #[tokio::test]
    async fn bind_refuses_a_symlinked_directory() {
        let rt = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        symlink(elsewhere.path(), rt.path().join("worklens")).unwrap();
        let err = IpcListener::bind(rt.path()).err().expect("must refuse");
        assert!(matches!(err, IpcError::UnsafeDir(_)), "{err:?}");
        assert!(!socket_path(elsewhere.path()).exists());
        assert!(!elsewhere.path().join("events.sock").exists());
    }

    #[tokio::test]
    async fn a_stale_socket_file_is_replaced() {
        let rt = tempfile::tempdir().unwrap();
        let dir = rt.path().join("worklens");
        std::fs::create_dir(&dir).unwrap();
        // Bind and drop a std listener: the file stays, nobody accepts.
        drop(std::os::unix::net::UnixListener::bind(socket_path(rt.path())).unwrap());
        assert!(socket_path(rt.path()).exists());
        let l = IpcListener::bind(rt.path()).unwrap();
        let mut inc = l.incoming();
        let mut c = connect(rt.path()).await;
        c.write_all(&frame(&hello("firefox"))).await.unwrap();
        c.write_all(&frame(&blur("W", 1))).await.unwrap();
        assert_eq!(next(&mut inc).await.host.browser, "firefox");
        assert_eq!(mode(&socket_path(rt.path())), 0o600);
    }

    #[tokio::test]
    async fn a_live_socket_means_already_running_and_is_left_alone() {
        let rt = tempfile::tempdir().unwrap();
        let first = IpcListener::bind(rt.path()).unwrap();
        let err = IpcListener::bind(rt.path()).err().expect("must refuse");
        assert!(matches!(err, IpcError::AlreadyRunning), "{err:?}");
        // The first instance still works.
        let mut inc = first.incoming();
        let mut c = connect(rt.path()).await;
        c.write_all(&frame(&hello("brave"))).await.unwrap();
        c.write_all(&frame(&blur("W", 1))).await.unwrap();
        assert_eq!(next(&mut inc).await.host.browser, "brave");
    }

    #[tokio::test]
    async fn two_hosts_interleave_with_their_own_attribution() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let mut inc = l.incoming();
        let mut a = connect(rt.path()).await;
        let mut b = connect(rt.path()).await;
        a.write_all(&frame(&hello("firefox"))).await.unwrap();
        b.write_all(&frame(&hello("chromium"))).await.unwrap();
        for i in 0..3 {
            a.write_all(&frame(&focus("A", i))).await.unwrap();
            b.write_all(&frame(&blur("B", i))).await.unwrap();
        }
        let mut from_a = Vec::new();
        let mut from_b = Vec::new();
        for _ in 0..6 {
            let m = next(&mut inc).await;
            match (m.host.browser.as_str(), m.event) {
                ("firefox", BrowserEvent::Focus(f)) => from_a.push(f.ts),
                ("chromium", BrowserEvent::Blur(x)) => from_b.push(x.ts),
                other => panic!("misattributed: {other:?}"),
            }
        }
        assert_eq!(from_a, [0, 1, 2]);
        assert_eq!(from_b, [0, 1, 2]);
    }

    #[tokio::test]
    async fn hello_info_rides_on_every_message() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let mut inc = l.incoming();
        let mut c = connect(rt.path()).await;
        c.write_all(&frame(&hello("zen"))).await.unwrap();
        c.write_all(&frame(&focus("W", 7))).await.unwrap();
        let m = next(&mut inc).await;
        assert_eq!(
            m.host,
            HostInfo {
                host_version: "0.1.0".into(),
                protocol: PROTOCOL,
                browser: "zen".into()
            }
        );
        assert_eq!(
            m.event,
            BrowserEvent::Focus(match focus("W", 7) {
                IpcMessage::Focus(f) => f,
                _ => unreachable!(),
            })
        );
    }

    /// A bad connection is closed and a good one still delivers afterwards.
    async fn bad_connection_is_closed_alone(bad: Vec<u8>) {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let mut inc = l.incoming();
        let mut good = connect(rt.path()).await;
        good.write_all(&frame(&hello("firefox"))).await.unwrap();
        good.write_all(&frame(&blur("G", 1))).await.unwrap();
        assert_eq!(next(&mut inc).await.host.browser, "firefox");
        let mut evil = connect(rt.path()).await;
        evil.write_all(&bad).await.unwrap();
        assert!(closed(&mut evil).await, "bad connection must be closed");
        good.write_all(&frame(&blur("G", 2))).await.unwrap();
        let m = next(&mut inc).await;
        assert!(matches!(m.event, BrowserEvent::Blur(Blur { ts: 2, .. })));
    }

    #[tokio::test]
    async fn malformed_json_after_hello_closes_only_that_connection() {
        let mut bytes = frame(&hello("chromium"));
        bytes.extend(raw_frame(b"{not json"));
        bad_connection_is_closed_alone(bytes).await;
    }

    #[tokio::test]
    async fn an_oversize_frame_closes_only_that_connection() {
        let mut bytes = frame(&hello("chromium"));
        bytes.extend((MAX_FRAME as u32 + 1).to_be_bytes());
        bytes.extend(vec![b'a'; 64]);
        bad_connection_is_closed_alone(bytes).await;
    }

    #[tokio::test]
    async fn a_huge_announced_length_is_refused_without_reading_it() {
        // 4 GiB - 1 announced, nothing follows: must close promptly rather
        // than wait for (or allocate) the body.
        let mut bytes = frame(&hello("chromium"));
        bytes.extend(u32::MAX.to_be_bytes());
        bad_connection_is_closed_alone(bytes).await;
    }

    #[tokio::test]
    async fn a_message_before_hello_closes_the_connection() {
        bad_connection_is_closed_alone(frame(&blur("W", 1))).await;
    }

    #[tokio::test]
    async fn a_second_hello_or_wrong_protocol_closes_the_connection() {
        let mut twice = frame(&hello("chromium"));
        twice.extend(frame(&hello("firefox")));
        bad_connection_is_closed_alone(twice).await;
        let wrong = frame(&IpcMessage::HostHello {
            host_version: "9".into(),
            protocol: PROTOCOL + 1,
            browser: "x".into(),
        });
        bad_connection_is_closed_alone(wrong).await;
    }

    #[tokio::test]
    async fn a_truncated_frame_then_hangup_delivers_nothing_and_does_not_hurt_others() {
        let mut bytes = frame(&hello("chromium"));
        let mut partial = frame(&blur("W", 1));
        partial.truncate(partial.len() - 3);
        bytes.extend(partial);
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let mut inc = l.incoming();
        let mut c = connect(rt.path()).await;
        c.write_all(&bytes).await.unwrap();
        drop(c);
        let mut ok = connect(rt.path()).await;
        ok.write_all(&frame(&hello("firefox"))).await.unwrap();
        ok.write_all(&frame(&blur("G", 5))).await.unwrap();
        let m = next(&mut inc).await;
        assert_eq!(m.host.browser, "firefox");
    }

    #[tokio::test]
    async fn incoming_has_a_single_consumer() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let _first = l.incoming();
        let mut second = l.incoming();
        let end = timeout(T, std::future::poll_fn(|cx| second.as_mut().poll_next(cx))).await;
        assert!(matches!(end, Ok(None)));
    }

    #[tokio::test]
    async fn dropping_the_listener_removes_the_socket_and_closes_connections() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let mut c = connect(rt.path()).await;
        c.write_all(&frame(&hello("firefox"))).await.unwrap();
        drop(l);
        assert!(closed(&mut c).await);
        assert!(!socket_path(rt.path()).exists());
    }
}
