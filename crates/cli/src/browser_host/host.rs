//! The relay state machine: native-messaging frames in, replies out, events
//! forwarded to the app over a [`Connector`]'s stream, buffered while the
//! app is absent. No clock, no threads and no sockets here: the caller (see
//! [`super::run`]) calls [`Host::tick`] every retry interval, reads the app
//! side of each new connection ([`Host::take_app_reader`]) on its own thread
//! and hands what it reads to [`Host::handle_app_frame`] and
//! [`Host::app_closed`], so tests drive reconnection without sleeping.
//!
//! On every (re)connect the host sends `hostHello` (with `buffered`, the
//! number of buffered messages that follow), flushes the buffer, then asks
//! the extension to `resync` (re-report its current tab). An app `resync`
//! is forwarded to the extension. A failed write to the app reconnects at
//! once (the failed message is buffered first, so it is flushed in order).

use std::collections::VecDeque;
use std::io::{self, Read, Write};

use worklens_core::browser_protocol::{
    AppMessage, BrowserMessage, FrameError, HostReply, IpcMessage, MAX_FRAME, PROTOCOL,
    write_ipc_frame, write_native_frame,
};

/// Messages kept while the app is absent (spec: 1,000, oldest dropped).
pub const BUFFER_CAPACITY: usize = 1000;
/// ... and at most this many encoded bytes (a focus carries a title and URL).
pub const BUFFER_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Opens the connection to the app. Tests use a fake; production a Unix
/// socket.
pub trait Connector {
    /// Host -> app.
    type Stream: Write;
    /// App -> host on the same connection, read on its own thread.
    type Reader: Read + Send + 'static;
    fn connect(&mut self) -> io::Result<(Self::Stream, Self::Reader)>;
    /// Closes a connection the host gave up on, so its reader ends.
    fn close(&mut self, stream: Self::Stream) {
        drop(stream);
    }
}

/// Why a frame was dropped; never carries the frame's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BadFrame {
    #[error("frame of {0} bytes exceeds 1 MiB")]
    TooLarge(usize),
    #[error("frame is not valid JSON")]
    NotJson,
    #[error("frame has no \"type\"")]
    MissingType,
    #[error("frame is not a known message")]
    Unknown,
    /// A focus or blur without a profile name and a token (spec F2 "nil").
    #[error("focus or blur without a profile and a token")]
    MissingIdentity,
}

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("bad frame: {0}")]
    BadFrame(BadFrame),
    /// Writing to the browser failed: it is gone, so the host exits.
    #[error("cannot write to the browser: {0}")]
    Browser(io::Error),
}

pub struct HostConfig {
    pub browser: String,
    pub host_version: String,
    pub capacity: usize,
    /// Total encoded bytes kept while the app is absent.
    pub max_bytes: usize,
}

pub struct Host<C: Connector, W: Write> {
    out: W,
    connector: C,
    cfg: HostConfig,
    conn: Option<C::Stream>,
    /// Counts connections; app input of an older one is ignored.
    generation: u64,
    /// The app side of the newest connection, until the caller takes it.
    new_reader: Option<(u64, C::Reader)>,
    /// Encoded message bodies, oldest first.
    buffer: VecDeque<Vec<u8>>,
    buffer_bytes: usize,
}

/// A focus or blur names its profile and carries a token.
fn has_identity(profile: Option<&str>, token: Option<&str>) -> bool {
    profile.is_some_and(|p| !p.trim().is_empty()) && token.is_some_and(|t| !t.is_empty())
}

impl<C: Connector, W: Write> Host<C, W> {
    pub fn new(out: W, connector: C, cfg: HostConfig) -> Self {
        Self {
            out,
            connector,
            cfg,
            conn: None,
            generation: 0,
            new_reader: None,
            buffer: VecDeque::new(),
            buffer_bytes: 0,
        }
    }

    #[cfg(test)]
    pub fn is_connected(&self) -> bool {
        self.conn.is_some()
    }

    #[cfg(test)]
    pub fn buffered_bytes(&self) -> usize {
        self.buffer_bytes
    }

    #[cfg(test)]
    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }

    /// Handles one native-messaging frame body.
    pub fn handle_frame(&mut self, frame: &[u8]) -> Result<(), HostError> {
        let value: serde_json::Value =
            serde_json::from_slice(frame).map_err(|_| HostError::BadFrame(BadFrame::NotJson))?;
        if !value.get("type").is_some_and(serde_json::Value::is_string) {
            return Err(HostError::BadFrame(BadFrame::MissingType));
        }
        let msg: BrowserMessage =
            serde_json::from_value(value).map_err(|_| HostError::BadFrame(BadFrame::Unknown))?;
        let msg = match msg {
            BrowserMessage::Hello(_) => {
                return self.reply(&HostReply::Hello {
                    host_version: self.cfg.host_version.clone(),
                    protocol: PROTOCOL,
                });
            }
            BrowserMessage::Focus(f) => {
                if !has_identity(f.profile.as_deref(), f.token.as_ref().map(|t| t.expose())) {
                    return Err(HostError::BadFrame(BadFrame::MissingIdentity));
                }
                IpcMessage::Focus(f)
            }
            BrowserMessage::Blur(b) => {
                if !has_identity(b.profile.as_deref(), b.token.as_ref().map(|t| t.expose())) {
                    return Err(HostError::BadFrame(BadFrame::MissingIdentity));
                }
                IpcMessage::Blur(b)
            }
        };
        self.forward(&msg)
    }

    /// Handles a frame the codec rejected as longer than 1 MiB: always a
    /// [`HostError::BadFrame`] for the caller to log; the loop carries on.
    pub fn handle_oversize(&mut self, len: usize) -> Result<(), HostError> {
        Err(HostError::BadFrame(BadFrame::TooLarge(len)))
    }

    /// Tries to (re)connect when disconnected: `hostHello` with the buffered
    /// count, the buffer, then a `resync` to the extension. Only a failed
    /// write to the browser is an error.
    pub fn tick(&mut self) -> Result<(), HostError> {
        if self.conn.is_some() {
            return Ok(());
        }
        let Ok((mut stream, reader)) = self.connector.connect() else {
            return Ok(());
        };
        let hello = IpcMessage::HostHello {
            host_version: self.cfg.host_version.clone(),
            protocol: PROTOCOL,
            browser: self.cfg.browser.clone(),
            buffered: Some(u32::try_from(self.buffer.len()).unwrap_or(u32::MAX)),
        };
        let Ok(body) = serde_json::to_vec(&hello) else {
            return Ok(());
        };
        if write_ipc_frame(&mut stream, &body).is_err() {
            self.connector.close(stream);
            return Ok(());
        }
        while let Some(front) = self.buffer.front() {
            match write_ipc_frame(&mut stream, front) {
                Ok(()) => {}
                // Cannot happen (bodies are checked before buffering), but
                // one unsendable body must never block the rest.
                Err(FrameError::TooLarge(_)) => {}
                Err(_) => {
                    self.connector.close(stream);
                    return Ok(());
                }
            }
            if let Some(done) = self.buffer.pop_front() {
                self.buffer_bytes -= done.len();
            }
        }
        eprintln!("worklens browser-host: connected to the app");
        self.generation += 1;
        self.new_reader = Some((self.generation, reader));
        self.conn = Some(stream);
        self.reply(&HostReply::Resync)
    }

    /// The app side of the newest connection, once: read it on a thread and
    /// pass its frames to [`Self::handle_app_frame`] and its end to
    /// [`Self::app_closed`], with the generation returned here.
    pub fn take_app_reader(&mut self) -> Option<(u64, C::Reader)> {
        self.new_reader.take()
    }

    /// A frame the app sent on connection `generation`: a `resync` is
    /// forwarded to the extension; anything else (or from an older
    /// connection) is ignored.
    pub fn handle_app_frame(&mut self, generation: u64, frame: &[u8]) -> Result<(), HostError> {
        if generation != self.generation || self.conn.is_none() {
            return Ok(());
        }
        match serde_json::from_slice::<AppMessage>(frame) {
            Ok(AppMessage::Resync) => self.reply(&HostReply::Resync),
            // A newer app may send more; never logged with content.
            Err(_) => Ok(()),
        }
    }

    /// The app closed connection `generation` (it quit or restarted): drop
    /// it; the next [`Self::tick`] reconnects.
    pub fn app_closed(&mut self, generation: u64) {
        if generation != self.generation {
            return;
        }
        if let Some(stream) = self.conn.take() {
            eprintln!("worklens browser-host: the app closed the connection");
            self.connector.close(stream);
        }
    }

    fn reply(&mut self, msg: &HostReply) -> Result<(), HostError> {
        let body = serde_json::to_vec(msg).map_err(|e| HostError::Browser(e.into()))?;
        write_native_frame(&mut self.out, &body).map_err(|e| match e {
            FrameError::Io(e) => HostError::Browser(e),
            other => HostError::Browser(io::Error::other(other.to_string())),
        })
    }

    /// Sends on the live connection, or buffers (dropping the oldest beyond
    /// the count and byte caps). When the write fails the message is
    /// buffered and the host reconnects at once. A message that cannot be
    /// encoded within the frame limit is dropped (it would fail on every
    /// connection) and logged without its content.
    fn forward(&mut self, msg: &IpcMessage) -> Result<(), HostError> {
        let body = match serde_json::to_vec(msg) {
            Ok(body) if body.len() <= MAX_FRAME => body,
            _ => {
                eprintln!("worklens browser-host: dropped a message too large to forward");
                return Ok(());
            }
        };
        let mut lost = false;
        if let Some(stream) = self.conn.as_mut() {
            if write_ipc_frame(stream, &body).is_ok() {
                return Ok(());
            }
            eprintln!("worklens browser-host: lost the app connection");
            lost = true;
            if let Some(stream) = self.conn.take() {
                self.connector.close(stream);
            }
        }
        self.buffer_bytes += body.len();
        self.buffer.push_back(body);
        while self.buffer.len() > self.cfg.capacity || self.buffer_bytes > self.cfg.max_bytes {
            match self.buffer.pop_front() {
                Some(old) => self.buffer_bytes -= old.len(),
                None => break,
            }
        }
        if lost { self.tick() } else { Ok(()) }
    }
}

#[cfg(test)]
pub(crate) mod fakes {
    use std::cell::RefCell;
    use std::collections::{HashSet, VecDeque};
    use std::io::{self, Read, Write};
    use std::rc::Rc;
    use std::sync::mpsc::{Receiver, Sender, channel};

    use worklens_core::browser_protocol::{IpcMessage, read_ipc_frame};

    use super::Connector;

    /// What the fake app has received, as frame bodies.
    #[derive(Default)]
    pub struct App {
        pub up: bool,
        /// The app comes up at this connection attempt (1-based).
        pub up_at_attempt: Option<usize>,
        pub received: Vec<u8>,
        pub connects: usize,
        /// Writes after this many bytes fail (simulates the app dying).
        pub fail_after: Option<usize>,
        /// Connections (1-based, by attempt) whose writes fail.
        pub dead: HashSet<usize>,
        /// Connections the host closed.
        pub closed: Vec<usize>,
        /// App -> host channels handed to the next connections, in order;
        /// when empty a connection gets one whose sender `keep` holds open.
        pub readers: VecDeque<Receiver<Vec<u8>>>,
        pub keep: Vec<Sender<Vec<u8>>>,
    }

    #[derive(Clone, Default)]
    pub struct FakeConnector(pub Rc<RefCell<App>>);

    pub struct FakeStream {
        app: Rc<RefCell<App>>,
        attempt: usize,
    }

    impl Write for FakeStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut app = self.app.borrow_mut();
            if app.dead.contains(&self.attempt) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if let Some(limit) = app.fail_after
                && app.received.len() + buf.len() > limit
            {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            app.received.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Bytes the fake app sends, chunk by chunk; ends when the sender drops.
    pub struct ChannelReader {
        rx: Receiver<Vec<u8>>,
        pending: io::Cursor<Vec<u8>>,
    }

    impl ChannelReader {
        pub fn new(rx: Receiver<Vec<u8>>) -> Self {
            Self {
                rx,
                pending: io::Cursor::new(Vec::new()),
            }
        }
    }

    impl Read for ChannelReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            loop {
                let n = self.pending.read(buf)?;
                if n > 0 {
                    return Ok(n);
                }
                match self.rx.recv() {
                    Ok(chunk) => self.pending = io::Cursor::new(chunk),
                    Err(_) => return Ok(0),
                }
            }
        }
    }

    impl Connector for FakeConnector {
        type Stream = FakeStream;
        type Reader = ChannelReader;
        fn connect(&mut self) -> io::Result<(FakeStream, ChannelReader)> {
            let mut app = self.0.borrow_mut();
            app.connects += 1;
            if app.up_at_attempt.is_some_and(|n| app.connects >= n) {
                app.up = true;
            }
            if !app.up {
                return Err(io::ErrorKind::ConnectionRefused.into());
            }
            let rx = match app.readers.pop_front() {
                Some(rx) => rx,
                None => {
                    let (tx, rx) = channel();
                    app.keep.push(tx);
                    rx
                }
            };
            let stream = FakeStream {
                app: self.0.clone(),
                attempt: app.connects,
            };
            Ok((stream, ChannelReader::new(rx)))
        }
        fn close(&mut self, stream: FakeStream) {
            self.0.borrow_mut().closed.push(stream.attempt);
        }
    }

    impl FakeConnector {
        pub fn messages(&self) -> Vec<IpcMessage> {
            let app = self.0.borrow();
            let mut r = std::io::Cursor::new(app.received.clone());
            let mut out = Vec::new();
            while let Some(body) = read_ipc_frame(&mut r).unwrap() {
                out.push(serde_json::from_slice(&body).unwrap());
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use worklens_core::browser_protocol::{IpcMessage, MAX_FRAME, PROTOCOL, read_native_frame};

    use super::fakes::FakeConnector;
    use super::*;

    fn host(app: &FakeConnector) -> Host<FakeConnector, Vec<u8>> {
        Host::new(
            Vec::new(),
            app.clone(),
            HostConfig {
                browser: "firefox".into(),
                host_version: "9.9.9".into(),
                capacity: BUFFER_CAPACITY,
                max_bytes: BUFFER_MAX_BYTES,
            },
        )
    }

    fn focus(n: i64) -> Vec<u8> {
        format!(
            r#"{{"type":"focus","profile":"Work","token":"t","url":"https://a.test/{n}","title":"T","ts":{n}}}"#
        )
        .into_bytes()
    }

    fn focus_ts(m: &IpcMessage) -> i64 {
        match m {
            IpcMessage::Focus(f) => f.ts,
            other => panic!("not a focus: {other:?}"),
        }
    }

    fn replies(host: &Host<FakeConnector, Vec<u8>>) -> Vec<Vec<u8>> {
        let mut r = std::io::Cursor::new(host.out.clone());
        let mut out = Vec::new();
        while let Some(b) = read_native_frame(&mut r).unwrap() {
            out.push(b);
        }
        out
    }

    #[test]
    fn hello_is_answered_at_once_with_exact_bytes_even_with_the_app_absent() {
        let app = FakeConnector::default();
        let mut h = host(&app);
        h.handle_frame(br#"{"type":"hello","profile":"Work","token":null,"extVersion":"0.1.0"}"#)
            .unwrap();
        let mut expected = Vec::new();
        let body = br#"{"type":"hello","hostVersion":"9.9.9","protocol":1}"#;
        expected.extend_from_slice(&u32::try_from(body.len()).unwrap().to_ne_bytes());
        expected.extend_from_slice(body);
        assert_eq!(h.out, expected);
        assert_eq!(h.buffered(), 0, "a hello is never forwarded");
    }

    #[test]
    fn a_hello_without_or_with_another_protocol_is_still_answered_with_ours() {
        let app = FakeConnector::default();
        let mut h = host(&app);
        h.handle_frame(br#"{"type":"hello","profile":null,"token":null,"extVersion":"0.1.0"}"#)
            .unwrap();
        h.handle_frame(
            br#"{"type":"hello","profile":null,"token":null,"extVersion":"0.1.0","protocol":7}"#,
        )
        .unwrap();
        let r = replies(&h);
        assert_eq!(r.len(), 2);
        for body in r {
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(v["protocol"], PROTOCOL);
            assert_eq!(v["hostVersion"], "9.9.9");
        }
    }

    #[test]
    fn bad_frames_are_dropped_without_content_and_the_next_is_forwarded() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up = true;
        let mut h = host(&app);
        h.tick().unwrap();
        let cases: [(&[u8], BadFrame); 4] = [
            (b"not json at all SECRET", BadFrame::NotJson),
            (br#"{"profile":"SECRET"}"#, BadFrame::MissingType),
            (br#"{"type":"nope","x":"SECRET"}"#, BadFrame::Unknown),
            (br#"{"type":"focus","ts":"SECRET"}"#, BadFrame::Unknown),
        ];
        for (frame, kind) in cases {
            let err = h.handle_frame(frame).unwrap_err();
            assert!(
                matches!(&err, HostError::BadFrame(k) if *k == kind),
                "{err:?}"
            );
            assert!(!err.to_string().contains("SECRET"), "{err}");
        }
        h.handle_frame(&focus(1)).unwrap();
        let msgs = app.messages();
        assert_eq!(msgs.len(), 2, "hostHello then the one good focus");
        assert_eq!(focus_ts(&msgs[1]), 1);
    }

    #[test]
    fn a_frame_over_one_mib_is_rejected_as_too_large_and_not_forwarded() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up = true;
        let mut h = host(&app);
        h.tick().unwrap();
        let err = h.handle_oversize(MAX_FRAME + 1).unwrap_err();
        assert!(matches!(
            err,
            HostError::BadFrame(BadFrame::TooLarge(n)) if n == MAX_FRAME + 1
        ));
        assert_eq!(app.messages().len(), 1, "only the hostHello");
    }

    #[test]
    fn connecting_sends_the_host_hello_once_before_any_event() {
        let app = FakeConnector::default();
        let mut h = host(&app);
        h.handle_frame(&focus(1)).unwrap();
        app.0.borrow_mut().up = true;
        h.tick().unwrap();
        h.handle_frame(&focus(2)).unwrap();
        h.tick().unwrap();
        let msgs = app.messages();
        assert_eq!(
            msgs[0],
            IpcMessage::HostHello {
                host_version: "9.9.9".into(),
                protocol: PROTOCOL,
                browser: "firefox".into(),
                buffered: Some(1),
            }
        );
        assert_eq!(msgs.len(), 3);
        assert_eq!(focus_ts(&msgs[1]), 1);
        assert_eq!(focus_ts(&msgs[2]), 2);
    }

    #[test]
    fn with_the_app_absent_1001_messages_keep_the_last_1000() {
        let app = FakeConnector::default();
        let mut h = host(&app);
        for n in 1..=1001 {
            h.handle_frame(&focus(n)).unwrap();
        }
        assert_eq!(h.buffered(), 1000);
        app.0.borrow_mut().up = true;
        h.tick().unwrap();
        let msgs = app.messages();
        assert_eq!(msgs.len(), 1001, "hostHello and 1000 events");
        assert_eq!(focus_ts(&msgs[1]), 2, "the oldest was dropped");
        assert_eq!(focus_ts(&msgs[1000]), 1001);
        assert_eq!(h.buffered(), 0);
    }

    #[test]
    fn each_tick_retries_and_a_reconnect_flushes_in_order() {
        let app = FakeConnector::default();
        let mut h = host(&app);
        h.handle_frame(&focus(1)).unwrap();
        h.tick().unwrap();
        h.tick().unwrap();
        assert!(!h.is_connected());
        assert_eq!(app.0.borrow().connects, 2);
        h.handle_frame(&focus(2)).unwrap();
        h.handle_frame(&focus(3)).unwrap();
        app.0.borrow_mut().up = true;
        h.tick().unwrap();
        assert!(h.is_connected());
        let ts: Vec<i64> = app.messages()[1..].iter().map(focus_ts).collect();
        assert_eq!(ts, [1, 2, 3]);
        h.tick().unwrap();
        assert_eq!(app.0.borrow().connects, 3, "no reconnect while connected");
    }

    #[test]
    fn a_broken_connection_buffers_again_and_reconnects_with_a_new_host_hello() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up = true;
        let mut h = host(&app);
        h.tick().unwrap();
        h.handle_frame(&focus(1)).unwrap();
        let sent = app.0.borrow().received.len();
        app.0.borrow_mut().fail_after = Some(sent);
        h.handle_frame(&focus(2)).unwrap();
        assert!(!h.is_connected());
        assert_eq!(h.buffered(), 1);
        {
            let mut a = app.0.borrow_mut();
            a.fail_after = None;
            a.received.clear();
        }
        h.tick().unwrap();
        let msgs = app.messages();
        assert!(matches!(msgs[0], IpcMessage::HostHello { .. }));
        assert_eq!(focus_ts(&msgs[1]), 2);
    }

    #[test]
    fn the_host_never_launches_anything_and_blur_is_forwarded() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up = true;
        let mut h = host(&app);
        h.tick().unwrap();
        h.handle_frame(br#"{"type":"blur","profile":"Work","token":"t","ts":4}"#)
            .unwrap();
        assert!(matches!(app.messages()[1], IpcMessage::Blur(_)));
    }

    #[test]
    fn every_hello_is_answered_even_without_ext_version() {
        let app = FakeConnector::default();
        let mut h = host(&app);
        h.handle_frame(br#"{"type":"hello"}"#).unwrap();
        h.handle_frame(br#"{"type":"hello","profile":"W","token":"t"}"#)
            .unwrap();
        assert_eq!(replies(&h).len(), 2);
    }

    /// A focus frame of exactly MAX_FRAME bytes that omits url and title:
    /// re-encoding adds `"url":null,"title":null`, so it no longer fits.
    fn frame_too_big_after_reencode() -> Vec<u8> {
        let wrap = |pad: &str| {
            format!(r#"{{"type":"focus","profile":"{pad}","token":"t","ts":1}}"#).into_bytes()
        };
        let pad = "p".repeat(MAX_FRAME - wrap("").len());
        let frame = wrap(&pad);
        assert_eq!(frame.len(), MAX_FRAME);
        frame
    }

    #[test]
    fn an_unencodable_message_is_dropped_without_blocking_the_flush() {
        let app = FakeConnector::default();
        let mut h = host(&app);
        h.handle_frame(&frame_too_big_after_reencode()).unwrap();
        assert_eq!(h.buffered(), 0, "never buffered");
        h.handle_frame(&focus(7)).unwrap();
        app.0.borrow_mut().up = true;
        h.tick().unwrap();
        let msgs = app.messages();
        assert_eq!(msgs.len(), 2, "hostHello and the normal event");
        assert_eq!(focus_ts(&msgs[1]), 7);
        // Connected: an unencodable message neither drops the connection nor
        // stops the next event.
        h.handle_frame(&frame_too_big_after_reencode()).unwrap();
        assert!(h.is_connected());
        h.handle_frame(&focus(8)).unwrap();
        assert_eq!(focus_ts(&app.messages()[2]), 8);
    }

    #[test]
    fn the_buffer_is_also_capped_by_total_bytes_dropping_the_oldest() {
        let app = FakeConnector::default();
        let mut h = host(&app);
        let big = |n: i64| {
            format!(
                r#"{{"type":"focus","profile":"W","token":"t","url":null,"title":"{}","ts":{n}}}"#,
                "t".repeat(700_000)
            )
            .into_bytes()
        };
        for n in 1..=20 {
            h.handle_frame(&big(n)).unwrap();
        }
        assert!(
            h.buffered_bytes() <= BUFFER_MAX_BYTES,
            "{}",
            h.buffered_bytes()
        );
        let before_flush = h.buffered();
        assert!((10..20).contains(&before_flush), "{before_flush}");
        app.0.borrow_mut().up = true;
        h.tick().unwrap();
        let msgs = app.messages();
        assert_eq!(focus_ts(msgs.last().unwrap()), 20, "the newest is kept");
        let kept = msgs.len() as i64 - 1;
        assert_eq!(kept as usize, before_flush);
        assert_eq!(focus_ts(&msgs[1]), 20 - kept + 1, "a contiguous newest run");
    }

    fn resync_count(host: &Host<FakeConnector, Vec<u8>>) -> usize {
        replies(host)
            .iter()
            .filter(|b| b.as_slice() == br#"{"type":"resync"}"#)
            .count()
    }

    #[test]
    fn each_connect_says_how_many_buffered_messages_follow_then_asks_for_a_resync() {
        let app = FakeConnector::default();
        let mut h = host(&app);
        h.handle_frame(&focus(1)).unwrap();
        h.handle_frame(&focus(2)).unwrap();
        assert_eq!(resync_count(&h), 0, "no resync while the app is absent");
        app.0.borrow_mut().up = true;
        h.tick().unwrap();
        let msgs = app.messages();
        assert!(
            matches!(
                msgs[0],
                IpcMessage::HostHello {
                    buffered: Some(2),
                    ..
                }
            ),
            "{:?}",
            msgs[0]
        );
        assert_eq!(msgs[1..].iter().map(focus_ts).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(resync_count(&h), 1, "after hostHello and the flush");
        // The next connection, with nothing buffered, says 0.
        let generation = h.take_app_reader().unwrap().0;
        h.app_closed(generation);
        app.0.borrow_mut().received.clear();
        h.tick().unwrap();
        assert!(matches!(
            app.messages()[0],
            IpcMessage::HostHello {
                buffered: Some(0),
                ..
            }
        ));
        assert_eq!(resync_count(&h), 2);
    }

    #[test]
    fn an_app_resync_is_forwarded_to_the_extension_and_other_input_ignored() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up = true;
        let mut h = host(&app);
        h.tick().unwrap();
        let (generation, _reader) = h.take_app_reader().expect("a reader per connection");
        assert!(h.take_app_reader().is_none(), "handed out once");
        assert_eq!(resync_count(&h), 1);
        h.handle_app_frame(generation, br#"{"type":"resync"}"#)
            .unwrap();
        assert_eq!(resync_count(&h), 2);
        for other in [&br#"{"type":"future"}"#[..], b"not json SECRET", b"{}"] {
            h.handle_app_frame(generation, other).unwrap();
        }
        // From an older connection: ignored.
        h.handle_app_frame(generation - 1, br#"{"type":"resync"}"#)
            .unwrap();
        assert_eq!(resync_count(&h), 2);
        assert_eq!(app.messages().len(), 1, "nothing goes back to the app");
    }

    #[test]
    fn the_app_closing_drops_the_connection_until_the_next_tick() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up = true;
        let mut h = host(&app);
        h.tick().unwrap();
        let (first, _) = h.take_app_reader().unwrap();
        h.app_closed(first);
        assert!(!h.is_connected());
        assert_eq!(app.0.borrow().closed, [1]);
        h.handle_frame(&focus(5)).unwrap();
        assert_eq!(h.buffered(), 1);
        h.tick().unwrap();
        assert!(h.is_connected());
        assert_eq!(app.0.borrow().connects, 2, "reconnected on the tick");
        let (second, _) = h.take_app_reader().unwrap();
        assert_ne!(first, second);
        // A late end of the first connection does not drop the second.
        h.app_closed(first);
        assert!(h.is_connected());
    }

    #[test]
    fn a_failed_write_reconnects_at_once_and_delivers_the_message() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up = true;
        let mut h = host(&app);
        h.tick().unwrap();
        app.0.borrow_mut().dead.insert(1);
        h.handle_frame(&focus(9)).unwrap();
        assert!(h.is_connected(), "reconnected without waiting for a tick");
        assert_eq!(app.0.borrow().connects, 2);
        assert_eq!(app.0.borrow().closed, [1]);
        let msgs = app.messages();
        assert!(matches!(
            msgs[1],
            IpcMessage::HostHello {
                buffered: Some(1),
                ..
            }
        ));
        assert_eq!(focus_ts(&msgs[2]), 9);
        assert_eq!(h.buffered(), 0);
        assert_eq!(resync_count(&h), 2);
    }

    #[test]
    fn a_focus_or_blur_without_profile_and_token_is_refused_without_content() {
        let app = FakeConnector::default();
        app.0.borrow_mut().up = true;
        let mut h = host(&app);
        h.tick().unwrap();
        let cases: [&[u8]; 7] = [
            br#"{"type":"focus","profile":null,"token":"t","url":"https://SECRET.test/","title":"SECRET","ts":1}"#,
            br#"{"type":"focus","profile":"Work","token":null,"url":"https://SECRET.test/","title":"SECRET","ts":1}"#,
            br#"{"type":"focus","url":"https://SECRET.test/","title":"SECRET","ts":1}"#,
            br#"{"type":"blur","profile":"Work","ts":1}"#,
            br#"{"type":"blur","token":"t","ts":1}"#,
            br#"{"type":"blur","profile":"  ","token":"t","ts":1}"#,
            br#"{"type":"blur","profile":"Work","token":"","ts":1}"#,
        ];
        for frame in cases {
            let err = h.handle_frame(frame).unwrap_err();
            assert!(
                matches!(err, HostError::BadFrame(BadFrame::MissingIdentity)),
                "{err:?}"
            );
            assert!(!err.to_string().contains("SECRET"), "{err}");
        }
        assert_eq!(app.messages().len(), 1, "only the hostHello");
        assert_eq!(h.buffered(), 0);
    }
}
