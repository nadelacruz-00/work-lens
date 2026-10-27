//! Wire protocol between the browser extension, the native host
//! (`worklens browser-host`) and the app's IPC listener (ruling S4). No OS
//! calls: the host (cli) and the listener (platform) share these types and
//! both frame codecs, so there is one place to change.
//!
//! * Native messaging (browser <-> host): 4-byte **native-endian** length +
//!   UTF-8 JSON, at most [`MAX_FRAME`] bytes ([`read_native_frame`],
//!   [`write_native_frame`]).
//! * Host <-> app socket: 4-byte **big-endian** length + JSON
//!   ([`read_ipc_frame`], [`write_ipc_frame`]), [`IpcMessage`] from the host
//!   and [`AppMessage`] from the app.
//!
//! # For S6 (mapping onto `pairing::ExtensionMessage`)
//!
//! The listener reads [`IpcMessage`]s. The first of a connection is
//! [`IpcMessage::HostHello`]; keep its `browser` (cut by pairing to 64
//! bytes) for the whole connection. Its `buffered` says how many of the
//! following messages are replayed from the host's buffer (events from
//! before this connection; S7 may log the count).
//!
//! **Resync.** The app may write [`AppMessage::Resync`] to a connection
//! (same framing); the host forwards it to the extension as
//! [`HostReply::Resync`], and also sends one by itself after every
//! (re)connect to the app. The extension answers by re-reporting its
//! current state freshly dated (a focus, or a blur for a private or
//! unreadable window; nothing from a profile that is not an active work
//! profile). For each [`IpcMessage::Focus`] or
//! [`IpcMessage::Blur`] build `pairing::ExtensionMessage`:
//! `browser` = the connection's `hostHello.browser`; `profile` = `profile`
//! (drop the message when `None`); `token` = `PairingToken::parse(token)`
//! (drop when `None` or malformed); `kind` = `BrowserKind::Focus` or
//! `Blur`; `url` and `title` = the focus message's (`None` for blur);
//! `ts_ms` = `ts`. The host never validates tokens or profiles. Tokens are
//! [`WireToken`]s (redacted `Debug`) and a focus message's `Debug` shows the
//! URL without query, fragment and userinfo and no title.

use std::fmt;
use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use crate::events::browser::clean_url;
use crate::time::Millis;

/// Protocol version, sent by the host in `hello` and `hostHello`; the
/// extension reads the same number from its `protocol.json`.
pub const PROTOCOL: u32 = 1;

/// Largest frame either codec reads or writes: 1 MiB (Chromium's
/// host-bound limit).
pub const MAX_FRAME: usize = 1024 * 1024;

/// Socket path of the app's event listener under a runtime directory:
/// `<runtime_dir>/worklens/events.sock`.
pub fn socket_path(runtime_dir: &std::path::Path) -> std::path::PathBuf {
    runtime_dir.join("worklens").join("events.sock")
}

/// Why a frame could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
    /// The announced length exceeds [`MAX_FRAME`]. A reader has consumed and
    /// discarded the body, so the next frame can still be read.
    #[error("frame of {0} bytes exceeds the limit")]
    TooLarge(usize),
    /// The stream ended inside a header or body.
    #[error("stream ended inside a frame")]
    Truncated,
}

#[derive(Clone, Copy)]
enum Order {
    Native,
    Big,
}

/// Fills `buf` from `r`; `Ok(false)` when the stream ended before the first
/// byte, [`FrameError::Truncated`] when it ended later.
fn fill<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<bool, FrameError> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) if got == 0 => return Ok(false),
            Ok(0) => return Err(FrameError::Truncated),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

fn read_frame<R: Read>(r: &mut R, order: Order) -> Result<Option<Vec<u8>>, FrameError> {
    let mut header = [0u8; 4];
    if !fill(r, &mut header)? {
        return Ok(None);
    }
    let len = match order {
        Order::Native => u32::from_ne_bytes(header),
        Order::Big => u32::from_be_bytes(header),
    } as usize;
    if len > MAX_FRAME {
        let skipped = io::copy(&mut r.by_ref().take(len as u64), &mut io::sink())?;
        if skipped < len as u64 {
            return Err(FrameError::Truncated);
        }
        return Err(FrameError::TooLarge(len));
    }
    let mut body = vec![0u8; len];
    if len > 0 && !fill(r, &mut body)? {
        return Err(FrameError::Truncated);
    }
    Ok(Some(body))
}

fn write_frame<W: Write>(w: &mut W, order: Order, body: &[u8]) -> Result<(), FrameError> {
    if body.len() > MAX_FRAME {
        return Err(FrameError::TooLarge(body.len()));
    }
    // MAX_FRAME fits in u32, checked above.
    let len = body.len() as u32;
    let header = match order {
        Order::Native => len.to_ne_bytes(),
        Order::Big => len.to_be_bytes(),
    };
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&header);
    frame.extend_from_slice(body);
    w.write_all(&frame)?;
    w.flush()?;
    Ok(())
}

/// Reads one native-messaging frame; `Ok(None)` on a clean end of stream
/// before a header.
pub fn read_native_frame<R: Read>(r: &mut R) -> Result<Option<Vec<u8>>, FrameError> {
    read_frame(r, Order::Native)
}

/// Writes one native-messaging frame and flushes.
pub fn write_native_frame<W: Write>(w: &mut W, body: &[u8]) -> Result<(), FrameError> {
    write_frame(w, Order::Native, body)
}

/// Reads one host <-> app frame; `Ok(None)` on a clean end of stream.
pub fn read_ipc_frame<R: Read>(r: &mut R) -> Result<Option<Vec<u8>>, FrameError> {
    read_frame(r, Order::Big)
}

/// Writes one host <-> app frame and flushes.
pub fn write_ipc_frame<W: Write>(w: &mut W, body: &[u8]) -> Result<(), FrameError> {
    write_frame(w, Order::Big, body)
}

/// A pairing token on the wire; `Debug` is redacted.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WireToken(String);

impl WireToken {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// The token text; callers must not log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for WireToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// `{"type":"hello",...}` from the extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub profile: Option<String>,
    pub token: Option<WireToken>,
    #[serde(default)]
    pub ext_version: Option<String>,
}

/// `{"type":"focus",...}`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Focus {
    pub profile: Option<String>,
    pub token: Option<WireToken>,
    pub url: Option<String>,
    pub title: Option<String>,
    pub ts: Millis,
}

impl fmt::Debug for Focus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Focus")
            .field("profile", &self.profile)
            .field("token", &self.token)
            .field("url", &clean_url(self.url.as_deref()))
            .field("title_len", &self.title.as_ref().map(String::len))
            .field("ts", &self.ts)
            .finish()
    }
}

/// `{"type":"blur",...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blur {
    pub profile: Option<String>,
    pub token: Option<WireToken>,
    pub ts: Millis,
}

/// A message from the extension to the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BrowserMessage {
    Hello(Hello),
    Focus(Focus),
    Blur(Blur),
}

/// A message from the host to the extension: the answer to its `hello`,
/// or a request to re-report its current state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HostReply {
    #[serde(rename_all = "camelCase")]
    Hello { host_version: String, protocol: u32 },
    /// `{"type":"resync"}`: report the focused tab now, freshly dated. The
    /// host sends it after every (re)connect to the app (after `hostHello`
    /// and the buffered flush) and forwards the app's [`AppMessage::Resync`].
    /// An extension that does not know it ignores it.
    Resync,
}

/// A message on the host <-> app socket from the host to the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum IpcMessage {
    #[serde(rename_all = "camelCase")]
    HostHello {
        host_version: String,
        protocol: u32,
        browser: String,
        /// How many buffered messages the host flushes right after this
        /// hello (events from before this connection). Absent from older
        /// hosts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        buffered: Option<u32>,
    },
    Focus(Focus),
    Blur(Blur),
}

/// A message on the host <-> app socket from the app to the host (same
/// framing). The host ignores types it does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AppMessage {
    /// `{"type":"resync"}`: the host forwards it to the extension as
    /// [`HostReply::Resync`] (the app sends it on Start and Resume).
    Resync,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn framed(order: Order, body: &[u8]) -> Vec<u8> {
        let n = u32::try_from(body.len()).unwrap();
        let mut v = match order {
            Order::Native => n.to_ne_bytes().to_vec(),
            Order::Big => n.to_be_bytes().to_vec(),
        };
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn native_frames_use_native_endian_and_ipc_frames_big_endian() {
        let mut native = Vec::new();
        write_native_frame(&mut native, b"{}").unwrap();
        assert_eq!(native, framed(Order::Native, b"{}"));
        let mut ipc = Vec::new();
        write_ipc_frame(&mut ipc, b"{}").unwrap();
        assert_eq!(ipc, [0, 0, 0, 2, b'{', b'}']);
    }

    #[test]
    fn frames_round_trip_and_clean_eof_is_none() {
        let mut buf = framed(Order::Big, b"one");
        buf.extend(framed(Order::Big, b""));
        let mut r = Cursor::new(buf);
        assert_eq!(read_ipc_frame(&mut r).unwrap().unwrap(), b"one");
        assert_eq!(read_ipc_frame(&mut r).unwrap().unwrap(), b"");
        assert!(read_ipc_frame(&mut r).unwrap().is_none());
        let mut r = Cursor::new(framed(Order::Native, b"x"));
        assert_eq!(read_native_frame(&mut r).unwrap().unwrap(), b"x");
        assert!(read_native_frame(&mut r).unwrap().is_none());
    }

    #[test]
    fn truncated_header_or_body_is_an_error() {
        let mut r = Cursor::new(vec![1, 0]);
        assert!(matches!(
            read_native_frame(&mut r),
            Err(FrameError::Truncated)
        ));
        let mut buf = framed(Order::Native, b"abcd");
        buf.truncate(6);
        let mut r = Cursor::new(buf);
        assert!(matches!(
            read_native_frame(&mut r),
            Err(FrameError::Truncated)
        ));
    }

    #[test]
    fn an_oversize_frame_is_skipped_so_the_next_one_reads() {
        let mut buf = framed(Order::Native, &vec![b'a'; MAX_FRAME + 1]);
        buf.extend(framed(Order::Native, b"next"));
        let mut r = Cursor::new(buf);
        assert!(matches!(
            read_native_frame(&mut r),
            Err(FrameError::TooLarge(n)) if n == MAX_FRAME + 1
        ));
        assert_eq!(read_native_frame(&mut r).unwrap().unwrap(), b"next");
    }

    #[test]
    fn exactly_the_limit_is_accepted_and_writing_over_it_is_refused() {
        let mut r = Cursor::new(framed(Order::Big, &vec![b'a'; MAX_FRAME]));
        assert_eq!(read_ipc_frame(&mut r).unwrap().unwrap().len(), MAX_FRAME);
        let mut out = Vec::new();
        assert!(matches!(
            write_ipc_frame(&mut out, &vec![0; MAX_FRAME + 1]),
            Err(FrameError::TooLarge(_))
        ));
        assert!(out.is_empty());
    }

    #[test]
    fn extension_messages_parse_with_nulls_and_camel_case() {
        let m: BrowserMessage = serde_json::from_str(
            r#"{"type":"hello","profile":null,"token":null,"extVersion":"0.1.0"}"#,
        )
        .unwrap();
        assert_eq!(
            m,
            BrowserMessage::Hello(Hello {
                profile: None,
                token: None,
                ext_version: Some("0.1.0".into())
            })
        );
        let m: BrowserMessage = serde_json::from_str(
            r#"{"type":"focus","profile":"Work","token":"ab","url":"https://a.test/x","title":"T","ts":5}"#,
        )
        .unwrap();
        assert!(matches!(m, BrowserMessage::Focus(Focus { ts: 5, .. })));
        let m: BrowserMessage =
            serde_json::from_str(r#"{"type":"blur","profile":"Work","token":"ab","ts":9}"#)
                .unwrap();
        assert!(matches!(m, BrowserMessage::Blur(Blur { ts: 9, .. })));
        let m: BrowserMessage =
            serde_json::from_str(r#"{"type":"hello","profile":"W","token":"t"}"#).unwrap();
        assert!(matches!(
            m,
            BrowserMessage::Hello(Hello {
                ext_version: None,
                ..
            })
        ));
        assert!(serde_json::from_str::<BrowserMessage>(r#"{"profile":"x"}"#).is_err());
        assert!(serde_json::from_str::<BrowserMessage>(r#"{"type":"nope"}"#).is_err());
    }

    #[test]
    fn host_reply_and_host_hello_serialise_exactly() {
        let reply = HostReply::Hello {
            host_version: "0.1.0".into(),
            protocol: PROTOCOL,
        };
        assert_eq!(
            serde_json::to_string(&reply).unwrap(),
            r#"{"type":"hello","hostVersion":"0.1.0","protocol":1}"#
        );
        let hello = IpcMessage::HostHello {
            host_version: "0.1.0".into(),
            protocol: PROTOCOL,
            browser: "firefox".into(),
            buffered: None,
        };
        assert_eq!(
            serde_json::to_string(&hello).unwrap(),
            r#"{"type":"hostHello","hostVersion":"0.1.0","protocol":1,"browser":"firefox"}"#
        );
    }

    #[test]
    fn resync_and_host_hello_with_buffered_serialise_exactly() {
        assert_eq!(
            serde_json::to_string(&HostReply::Resync).unwrap(),
            r#"{"type":"resync"}"#
        );
        assert_eq!(
            serde_json::to_string(&AppMessage::Resync).unwrap(),
            r#"{"type":"resync"}"#
        );
        assert_eq!(
            serde_json::from_str::<AppMessage>(r#"{"type":"resync"}"#).unwrap(),
            AppMessage::Resync
        );
        let hello = IpcMessage::HostHello {
            host_version: "0.1.0".into(),
            protocol: PROTOCOL,
            browser: "zen".into(),
            buffered: Some(3),
        };
        assert_eq!(
            serde_json::to_string(&hello).unwrap(),
            r#"{"type":"hostHello","hostVersion":"0.1.0","protocol":1,"browser":"zen","buffered":3}"#
        );
        // An older host sends no `buffered`.
        let old: IpcMessage = serde_json::from_str(
            r#"{"type":"hostHello","hostVersion":"0.1.0","protocol":1,"browser":"zen"}"#,
        )
        .unwrap();
        assert!(matches!(old, IpcMessage::HostHello { buffered: None, .. }));
    }

    /// The golden wire fixtures in `extensions/browser/fixtures/` are what
    /// the extension's tests produce (`ext-*`) and consume (`host-*`).
    #[test]
    fn the_extensions_golden_fixtures_match_these_types() {
        let token = "ab".repeat(32);
        let hello: BrowserMessage = serde_json::from_str(include_str!(
            "../../../extensions/browser/fixtures/ext-hello.json"
        ))
        .unwrap();
        assert_eq!(
            hello,
            BrowserMessage::Hello(Hello {
                profile: Some("Work".into()),
                token: Some(WireToken::new(token.clone())),
                ext_version: Some("0.1.0".into()),
            })
        );
        let focus: BrowserMessage = serde_json::from_str(include_str!(
            "../../../extensions/browser/fixtures/ext-focus.json"
        ))
        .unwrap();
        assert_eq!(
            focus,
            BrowserMessage::Focus(Focus {
                profile: Some("Work".into()),
                token: Some(WireToken::new(token.clone())),
                url: Some("https://jira.test/browse/W-1?q=secret".into()),
                title: Some("W-1 Jira".into()),
                ts: 1_760_000_000_000,
            })
        );
        let blur: BrowserMessage = serde_json::from_str(include_str!(
            "../../../extensions/browser/fixtures/ext-blur.json"
        ))
        .unwrap();
        assert_eq!(
            blur,
            BrowserMessage::Blur(Blur {
                profile: Some("Work".into()),
                token: Some(WireToken::new(token)),
                ts: 1_760_000_000_000,
            })
        );
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        assert_eq!(
            serde_json::to_value(HostReply::Hello {
                host_version: "0.1.0".into(),
                protocol: PROTOCOL,
            })
            .unwrap(),
            json(include_str!(
                "../../../extensions/browser/fixtures/host-hello.json"
            ))
        );
        assert_eq!(
            serde_json::to_value(HostReply::Resync).unwrap(),
            json(include_str!(
                "../../../extensions/browser/fixtures/host-resync.json"
            ))
        );
    }

    /// `extensions/browser/protocol.json` is the extension's copy of these
    /// constants.
    #[test]
    fn the_extensions_protocol_json_agrees_with_core() {
        let file: serde_json::Value =
            serde_json::from_str(include_str!("../../../extensions/browser/protocol.json"))
                .unwrap();
        assert_eq!(file["protocol"], PROTOCOL);
        assert_eq!(file["maxUrlBytes"], crate::events::browser::MAX_URL_BYTES);
        assert_eq!(file["maxTitleBytes"], crate::events::MAX_TITLE_BYTES);
    }

    #[test]
    fn debug_hides_the_token_the_query_and_the_title() {
        let f = Focus {
            profile: Some("Work".into()),
            token: Some(WireToken::new("secrettoken")),
            url: Some("https://a.test/p?secret=1#frag".into()),
            title: Some("Private title".into()),
            ts: 1,
        };
        let dbg = format!("{f:?} {:?}", BrowserMessage::Focus(f.clone()));
        assert!(!dbg.contains("secrettoken"));
        assert!(!dbg.contains("secret=1"));
        assert!(!dbg.contains("frag"));
        assert!(!dbg.contains("Private title"));
        assert!(dbg.contains("https://a.test/p"));
    }

    #[test]
    fn debug_of_non_ascii_messages_never_panics() {
        for n in 2040..2052 {
            let f = Focus {
                profile: Some("\u{e9}".into()),
                token: Some(WireToken::new("\u{20ac}")),
                url: Some(format!("https://a.test/{}\u{1F600}?\u{e9}", "a".repeat(n))),
                title: Some("\u{e9}".repeat(n)),
                ts: 1,
            };
            let _ = format!("{f:?}");
        }
    }

    #[test]
    fn socket_path_is_under_the_worklens_directory() {
        assert_eq!(
            socket_path(std::path::Path::new("/run/user/1")),
            std::path::PathBuf::from("/run/user/1/worklens/events.sock")
        );
    }
}
