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
//! `hostHello`, a `hostHello` with another protocol, a malformed frame, no
//! `hostHello` within 5 s, or a frame whose announced length exceeds
//! [`MAX_FRAME`] is closed (as is any connection beyond the 32nd); the
//! others are unaffected. After `hostHello`, a well-formed message of an
//! unknown `type` is ignored (a `tracing` warning once per connection, without content)
//! so a newer host can add message types. The announced length is checked
//! before any body is read, so a peer cannot make us allocate more than
//! 1 MiB.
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
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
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

/// Per-connection limits (injectable for tests).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub hello_timeout: std::time::Duration,
    pub max_connections: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            hello_timeout: std::time::Duration::from_secs(5),
            max_connections: 32,
        }
    }
}

pub struct IpcListener {
    path: PathBuf,
    /// (dev, inode) of the socket we bound; Drop unlinks only that.
    ino: (u64, u64),
    /// Held for the listener's lifetime (released after `Drop::drop`).
    _lock: fs::File,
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
    ///
    /// check -> unlink -> bind runs under an exclusive lock on
    /// `worklens/events.lock` (0600) that the listener holds for its whole
    /// life, so two instances racing for a stale socket cannot both win: the
    /// loser gets [`IpcError::AlreadyRunning`]. The connect used to detect a
    /// live socket is a blocking `std` connect; the directory is 0700 and the
    /// socket same-user, so a stalled peer is the user's own process.
    pub fn bind(runtime_dir: &Path) -> Result<Self, IpcError> {
        Self::bind_with(runtime_dir, Limits::default())
    }

    pub(crate) fn bind_with(runtime_dir: &Path, limits: Limits) -> Result<Self, IpcError> {
        let dir = prepare_dir(runtime_dir)?;
        let lock = take_lock(&dir)?;
        let path = socket_path(runtime_dir);
        clear_stale(&path)?;
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let meta = fs::symlink_metadata(&path)?;
        let ino = (meta.dev(), meta.ino());
        let (tx, rx) = mpsc::channel(QUEUE);
        let accept = tokio::spawn(accept_loop(listener, tx, limits)).abort_handle();
        Ok(Self {
            path,
            ino,
            _lock: lock,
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
        // Only our own socket: after a crash-and-restart race the path may
        // hold another instance's.
        if let Ok(meta) = fs::symlink_metadata(&self.path)
            && (meta.dev(), meta.ino()) == self.ino
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// The uid the socket directory must belong to. On Linux the owner of
/// `/proc/self` is the process's effective uid (root-owned only for a
/// non-dumpable process, which then refuses a user-owned directory: fail
/// closed); elsewhere, or when `/proc` is unreadable, the runtime
/// directory's owner stands in (it is the user's own `XDG_RUNTIME_DIR`).
fn our_uid(runtime_dir: &Path) -> io::Result<u32> {
    #[cfg(target_os = "linux")]
    if let Ok(meta) = fs::metadata("/proc/self") {
        return Ok(meta.uid());
    }
    Ok(fs::metadata(runtime_dir)?.uid())
}

fn take_lock(dir: &Path) -> Result<fs::File, IpcError> {
    use std::fs::TryLockError;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join("events.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(IpcError::AlreadyRunning),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn prepare_dir(runtime_dir: &Path) -> Result<PathBuf, IpcError> {
    let ours = our_uid(runtime_dir)?;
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

async fn accept_loop(listener: UnixListener, tx: mpsc::Sender<HostMessage>, limits: Limits) {
    let slots = Arc::new(Semaphore::new(limits.max_connections));
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => match slots.clone().try_acquire_owned() {
                    Ok(permit) => {
                        conns.spawn(connection(stream, tx.clone(), limits.hello_timeout, permit));
                    }
                    // Over the cap: closed at once.
                    Err(_) => drop(stream),
                },
                // fd exhaustion and the like: keep serving the others.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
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

async fn connection(
    mut stream: UnixStream,
    tx: mpsc::Sender<HostMessage>,
    hello_timeout: Duration,
    _permit: OwnedSemaphorePermit,
) {
    let mut host: Option<HostInfo> = None;
    let mut warned = false;
    loop {
        let body = if host.is_none() {
            match tokio::time::timeout(hello_timeout, read_frame(&mut stream)).await {
                Ok(Some(b)) => b,
                _ => return,
            }
        } else {
            match read_frame(&mut stream).await {
                Some(b) => b,
                None => return,
            }
        };
        let msg = match serde_json::from_slice::<IpcMessage>(&body) {
            Ok(m) => m,
            Err(_) if host.is_some() && is_unknown_type(&body) => {
                // Forward compatible: a newer host may send more types.
                if !std::mem::replace(&mut warned, true) {
                    tracing::warn!("ignoring a browser-host message of an unknown type");
                }
                continue;
            }
            Err(_) => return,
        };
        match (msg, &host) {
            (
                IpcMessage::HostHello {
                    host_version,
                    protocol,
                    browser,
                    ..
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

/// A JSON object whose `"type"` is a string that is none of ours.
fn is_unknown_type(body: &[u8]) -> bool {
    let Ok(serde_json::Value::Object(o)) = serde_json::from_slice(body) else {
        return false;
    };
    matches!(o.get("type"), Some(serde_json::Value::String(t))
        if !matches!(t.as_str(), "hostHello" | "focus" | "blur"))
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
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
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
            buffered: None,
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
            buffered: None,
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

    fn limits(hello_ms: u64, max: usize) -> Limits {
        Limits {
            hello_timeout: Duration::from_millis(hello_ms),
            max_connections: max,
        }
    }

    #[tokio::test]
    async fn a_connection_that_never_says_hello_is_closed_after_the_deadline() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind_with(rt.path(), limits(150, 32)).unwrap();
        let mut idle = connect(rt.path()).await;
        assert!(closed(&mut idle).await);
        // Others are unaffected.
        let mut inc = l.incoming();
        let mut c = connect(rt.path()).await;
        c.write_all(&frame(&hello("firefox"))).await.unwrap();
        c.write_all(&frame(&blur("W", 1))).await.unwrap();
        assert_eq!(next(&mut inc).await.host.browser, "firefox");
    }

    #[tokio::test]
    async fn the_deadline_does_not_apply_after_hello() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind_with(rt.path(), limits(100, 32)).unwrap();
        let mut inc = l.incoming();
        let mut c = connect(rt.path()).await;
        c.write_all(&frame(&hello("firefox"))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        c.write_all(&frame(&blur("W", 1))).await.unwrap();
        assert_eq!(next(&mut inc).await.host.browser, "firefox");
    }

    #[tokio::test]
    async fn connections_over_the_cap_are_closed_immediately() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind_with(rt.path(), limits(5000, 2)).unwrap();
        let mut inc = l.incoming();
        let mut a = connect(rt.path()).await;
        let mut b = connect(rt.path()).await;
        a.write_all(&frame(&hello("a"))).await.unwrap();
        b.write_all(&frame(&hello("b"))).await.unwrap();
        a.write_all(&frame(&blur("A", 1))).await.unwrap();
        b.write_all(&frame(&blur("B", 1))).await.unwrap();
        next(&mut inc).await;
        next(&mut inc).await;
        let mut extra = connect(rt.path()).await;
        assert!(closed(&mut extra).await);
        // A slot frees up when one of the two goes away.
        drop(a);
        let mut again = None;
        for _ in 0..50 {
            let mut c = connect(rt.path()).await;
            let _ = c.write_all(&frame(&hello("c"))).await;
            let _ = c.write_all(&frame(&blur("C", 1))).await;
            if let Ok(m) = timeout(
                Duration::from_millis(100),
                std::future::poll_fn(|cx| inc.as_mut().poll_next(cx)),
            )
            .await
            {
                again = m;
                break;
            }
        }
        assert_eq!(again.unwrap().host.browser, "c");
    }

    #[tokio::test]
    async fn drop_leaves_a_socket_that_is_no_longer_ours() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let path = socket_path(rt.path());
        // Move ours aside (keeps its inode alive), put someone else's there.
        let aside = rt.path().join("worklens").join("aside.sock");
        std::fs::rename(&path, &aside).unwrap();
        let _other = std::os::unix::net::UnixListener::bind(&path).unwrap();
        drop(l);
        assert!(path.exists(), "drop removed a socket that was not ours");
    }

    #[tokio::test]
    async fn a_non_socket_file_at_the_socket_path_is_refused_and_left_alone() {
        let rt = tempfile::tempdir().unwrap();
        let dir = rt.path().join("worklens");
        std::fs::create_dir(&dir).unwrap();
        let path = socket_path(rt.path());
        std::fs::write(&path, b"precious").unwrap();
        let err = IpcListener::bind(rt.path()).err().expect("must refuse");
        assert!(matches!(err, IpcError::UnsafeDir(_)), "{err:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"precious");
    }

    #[tokio::test]
    async fn an_unknown_message_type_after_hello_is_ignored() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let mut inc = l.incoming();
        let mut c = connect(rt.path()).await;
        c.write_all(&frame(&hello("firefox"))).await.unwrap();
        c.write_all(&raw_frame(br#"{"type":"future","x":1}"#))
            .await
            .unwrap();
        c.write_all(&raw_frame(br#"{"type":"future2"}"#))
            .await
            .unwrap();
        c.write_all(&frame(&blur("W", 9))).await.unwrap();
        let m = next(&mut inc).await;
        assert!(matches!(m.event, BrowserEvent::Blur(Blur { ts: 9, .. })));
    }

    #[tokio::test]
    async fn an_unknown_type_before_hello_or_a_broken_known_type_closes() {
        bad_connection_is_closed_alone(raw_frame(br#"{"type":"future"}"#)).await;
        let mut b = frame(&hello("chromium"));
        b.extend(raw_frame(br#"{"type":"focus","profile":"W"}"#));
        bad_connection_is_closed_alone(b).await;
    }

    #[tokio::test]
    async fn a_flooding_peer_does_not_starve_another_connection() {
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let mut inc = l.incoming();
        let mut flood = connect(rt.path()).await;
        let mut bytes = frame(&hello("flooder"));
        for i in 0..5000 {
            bytes.extend(frame(&blur("F", i)));
        }
        let writer = tokio::spawn(async move {
            let _ = flood.write_all(&bytes).await;
            flood
        });
        let mut good = connect(rt.path()).await;
        good.write_all(&frame(&hello("good"))).await.unwrap();
        good.write_all(&frame(&blur("G", 1))).await.unwrap();
        let mut seen = 0;
        loop {
            let m = next(&mut inc).await;
            seen += 1;
            if m.host.browser == "good" {
                break;
            }
        }
        assert!(
            seen < 3000,
            "good message arrived only after {seen} flood messages"
        );
        writer.abort();
    }

    #[test]
    fn two_instances_racing_for_a_stale_socket_yield_exactly_one_winner() {
        for _ in 0..20 {
            let rt = tempfile::tempdir().unwrap();
            let dir = rt.path().join("worklens");
            std::fs::create_dir(&dir).unwrap();
            drop(std::os::unix::net::UnixListener::bind(socket_path(rt.path())).unwrap());
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let (b, p) = (barrier.clone(), rt.path().to_path_buf());
                    std::thread::spawn(move || {
                        let runtime = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .unwrap();
                        let guard = runtime.enter();
                        b.wait();
                        let r = IpcListener::bind(&p);
                        drop(guard);
                        (runtime, r)
                    })
                })
                .collect();
            let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            let winners = results.iter().filter(|(_, r)| r.is_ok()).count();
            assert_eq!(
                winners,
                1,
                "{:?}",
                results
                    .iter()
                    .map(|(_, r)| r.as_ref().err())
                    .collect::<Vec<_>>()
            );
            for (_, r) in &results {
                if let Err(e) = r {
                    assert!(matches!(e, IpcError::AlreadyRunning), "{e:?}");
                }
            }
            assert!(std::os::unix::net::UnixStream::connect(socket_path(rt.path())).is_ok());
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn on_linux_ours_is_the_owner_of_proc_self() {
        let rt = tempfile::tempdir().unwrap();
        let uid = std::fs::metadata("/proc/self").unwrap().uid();
        assert_eq!(our_uid(rt.path()).unwrap(), uid);
    }

    /// Counts `tracing` events at WARN, remembering their formatted fields.
    struct Warns(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl tracing::Subscriber for Warns {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if *event.metadata().level() == tracing::Level::WARN {
                self.0.lock().unwrap().push(format!("{event:?}"));
            }
        }
    }

    #[tokio::test]
    async fn unknown_types_warn_once_per_connection_through_tracing_without_content() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let _guard = tracing::subscriber::set_default(Warns(seen.clone()));
        let rt = tempfile::tempdir().unwrap();
        let l = IpcListener::bind(rt.path()).unwrap();
        let mut inc = l.incoming();
        let mut c = connect(rt.path()).await;
        c.write_all(&frame(&hello("firefox"))).await.unwrap();
        for _ in 0..2 {
            c.write_all(&raw_frame(br#"{"type":"future","secret":"s3cret"}"#))
                .await
                .unwrap();
        }
        c.write_all(&frame(&blur("W", 1))).await.unwrap();
        next(&mut inc).await;
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(!seen[0].contains("s3cret") && !seen[0].contains("future"));
    }
}
