//! `worklens probe browser`: measures how long a browser event takes from the
//! extension's timestamp to the app's IPC listener (the privacy gate only
//! trusts a browser event within 500 ms of the window focus).
//!
//! Output is one line per message, kind and browser family only: never a URL,
//! title, profile name or token. Messages a host replays from its buffer
//! when it connects (`hostHello.buffered`) are printed as `replayed` and kept
//! out of the percentiles: their delay is the wait for the connection.
//! Hosts connecting and leaving are noted on stderr.

use std::future::Future;
use std::io::Write;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use clap::Args;
use worklens_core::time::Clock;
use worklens_platform::BoxStream;
use worklens_platform::ipc::{BrowserEvent, HostMessage, IpcError, IpcEvent, IpcListener};

use super::{fail, percentile};
use crate::import_v1::Failure;

#[derive(Debug, Args)]
pub struct Browser {
    /// How long to listen, in seconds.
    #[arg(long, required_unless_present = "duration_ms")]
    seconds: Option<u64>,
    /// Directory to bind in instead of the default run dir (tests).
    #[arg(long, hide = true)]
    run_dir: Option<PathBuf>,
    /// Listen for this many milliseconds instead of `--seconds` (tests).
    #[arg(long, hide = true, conflicts_with = "seconds")]
    duration_ms: Option<u64>,
}

/// Latencies of the run, in receive order (milliseconds, may be negative
/// when the clocks disagree).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub latency_ms: Vec<i64>,
    /// Messages a host replayed from its buffer on connect: events from
    /// before it connected, whose delay is not extension-to-app latency.
    pub replayed: usize,
    pub interrupted: bool,
}

fn ext_ts(msg: &HostMessage) -> i64 {
    match &msg.event {
        BrowserEvent::Focus(f) => f.ts,
        BrowserEvent::Blur(b) => b.ts,
    }
}

/// One output line for a message received at `host_ts`.
pub fn message_line(msg: &HostMessage, host_ts: i64) -> String {
    let kind = match &msg.event {
        BrowserEvent::Focus(_) => "focus",
        BrowserEvent::Blur(_) => "blur",
    };
    format!(
        "host_ts_minus_ext_ts={} kind={kind} browser={}",
        host_ts.saturating_sub(ext_ts(msg)),
        msg.host.browser
    )
}

/// The output line for a message the host replayed from its buffer: no
/// latency (it waited for the connection, not for the pipeline).
pub fn replayed_line(msg: &HostMessage) -> String {
    let kind = match &msg.event {
        BrowserEvent::Focus(_) => "focus",
        BrowserEvent::Blur(_) => "blur",
    };
    format!("replayed kind={kind} browser={}", msg.host.browser)
}

/// The summary line (with trailing newline): live messages, replayed ones
/// (not in the percentiles) and the percentiles. A negative latency (host
/// clock behind the browser's) counts as 0 in the percentiles.
pub fn summary(stats: &Stats) -> String {
    let mut sorted: Vec<u64> = stats
        .latency_ms
        .iter()
        .map(|&ms| u64::try_from(ms).unwrap_or(0))
        .collect();
    sorted.sort_unstable();
    format!(
        "messages={} replayed={} latency_ms_p50={} latency_ms_p95={}\n",
        sorted.len(),
        stats.replayed,
        percentile(&sorted, 50),
        percentile(&sorted, 95)
    )
}

pub fn run(args: Browser) -> Result<(), Failure> {
    let duration = match (args.duration_ms, args.seconds) {
        (Some(ms), _) => Duration::from_millis(ms),
        (None, Some(s)) => Duration::from_secs(s),
        (None, None) => return Err(fail(2, "give --seconds")),
    };
    if duration.is_zero() {
        return Err(fail(
            2,
            "the run time must be positive: use --seconds 1 or more",
        ));
    }
    let runtime_dir = match args.run_dir.or_else(worklens_core::paths::run_dir) {
        Some(dir) => dir,
        None => return Err(fail(2, "HOME is not set; pass --run-dir <dir>")),
    };
    worklens_core::paths::ensure_private_dir(&runtime_dir)
        .map_err(|e| fail(1, format!("cannot create {}: {e}", runtime_dir.display())))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| fail(1, format!("cannot start the async runtime: {e}")))?;
    let stats = runtime.block_on(async {
        let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .map_err(|e| fail(1, format!("cannot handle Ctrl-C: {e}")))?;
        let interrupt = Box::pin(async move {
            sigint.recv().await;
        });
        // Never takes over: an app that owns the socket is `AlreadyRunning`.
        let listener = IpcListener::bind(&runtime_dir).map_err(|e| match e {
            IpcError::AlreadyRunning => fail(
                1,
                "another WorkLens instance is listening on the browser socket; \
                 quit the app first (the probe never takes over its socket)",
            ),
            e => fail(
                1,
                format!("cannot listen in {}: {e}", runtime_dir.display()),
            ),
        })?;
        eprintln!(
            "worklens: listening for {} s; wait for \"host connected\" (up to 5 s), then focus browser windows",
            duration.as_secs_f32().round()
        );
        let mut stdout = std::io::stdout();
        let stats = collect(
            listener.incoming(),
            &|| worklens_core::time::SystemClock.now_ms(),
            duration,
            interrupt,
            &mut stdout,
            &mut std::io::stderr(),
        )
        .await;
        Ok::<_, Failure>(stats)
    })?;
    // A closed stdout must not panic the probe.
    let _ = write!(std::io::stdout(), "{}", summary(&stats));
    if stats.interrupted {
        return Err(fail(130, "interrupted"));
    }
    Ok(())
}

async fn next_event(stream: &mut BoxStream<'static, IpcEvent>) -> Option<IpcEvent> {
    std::future::poll_fn(|cx| futures_core::Stream::poll_next(Pin::new(&mut *stream), cx)).await
}

/// Reads events until `duration` passes or `interrupt` completes, writing a
/// line per message to `out` and a line per host connecting or leaving to
/// `notes`. The first `buffered` messages after a host's `hostHello` are
/// counted as replayed, not as latencies. `now_ms` is the host clock.
pub async fn collect(
    mut incoming: BoxStream<'static, IpcEvent>,
    now_ms: &(dyn Fn() -> i64 + Sync),
    duration: Duration,
    mut interrupt: Pin<Box<dyn Future<Output = ()> + Send>>,
    out: &mut (dyn Write + Send),
    notes: &mut (dyn Write + Send),
) -> Stats {
    let mut stats = Stats::default();
    // Per connection: replayed messages still to come.
    let mut replaying = std::collections::HashMap::new();
    let deadline = tokio::time::sleep(duration);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            () = &mut deadline => break,
            () = &mut interrupt => {
                stats.interrupted = true;
                break;
            }
            event = next_event(&mut incoming) => {
                let (conn, msg) = match event {
                    None => break,
                    Some(IpcEvent::Message { conn, message }) => (conn, message),
                    Some(IpcEvent::Connected { conn, host, buffered }) => {
                        replaying.insert(conn, buffered);
                        let _ = writeln!(
                            notes,
                            "worklens: host connected: browser={} replaying={buffered}",
                            host.browser
                        );
                        continue;
                    }
                    Some(IpcEvent::Disconnected { conn }) => {
                        replaying.remove(&conn);
                        let _ = writeln!(notes, "worklens: host disconnected");
                        continue;
                    }
                    // A second desktop launch; the probe has no window.
                    Some(IpcEvent::ShowRequested) => continue,
                    Some(IpcEvent::Rejected { .. }) => {
                        let _ = writeln!(
                            notes,
                            "worklens: refused a host of another protocol (reinstall the browser helper)"
                        );
                        continue;
                    }
                };
                let host_ts = now_ms();
                // The first `buffered` messages after a hostHello are the
                // host's replay of events from before it connected.
                if let Some(left) = replaying.get_mut(&conn).filter(|n| **n > 0) {
                    *left -= 1;
                    stats.replayed += 1;
                    let _ = writeln!(out, "{}", replayed_line(&msg));
                } else {
                    let _ = writeln!(out, "{}", message_line(&msg, host_ts));
                    stats.latency_ms.push(host_ts.saturating_sub(ext_ts(&msg)));
                }
                let _ = out.flush();
            }
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use worklens_core::browser_protocol::{Blur, Focus, WireToken};
    use worklens_platform::ipc::{BrowserEvent, HostInfo};

    fn host(browser: &str) -> HostInfo {
        HostInfo {
            host_version: "0".into(),
            protocol: 1,
            browser: browser.into(),
        }
    }

    fn focus(browser: &str, ts: i64) -> HostMessage {
        HostMessage {
            host: host(browser),
            event: BrowserEvent::Focus(Focus {
                profile: Some("Secret Client Profile".into()),
                token: Some(WireToken::new("tok-abcdef")),
                url: Some("https://secret.example/path?q=1".into()),
                title: Some("Merger Plan".into()),
                ts,
            }),
        }
    }

    fn blur(browser: &str, ts: i64) -> HostMessage {
        HostMessage {
            host: host(browser),
            event: BrowserEvent::Blur(Blur {
                profile: Some("Secret Client Profile".into()),
                token: Some(WireToken::new("tok-abcdef")),
                ts,
            }),
        }
    }

    #[test]
    fn a_line_has_latency_kind_and_browser_and_nothing_else() {
        assert_eq!(
            message_line(&focus("zen", 1_000), 1_042),
            "host_ts_minus_ext_ts=42 kind=focus browser=zen"
        );
        assert_eq!(
            message_line(&blur("chromium", 2_000), 1_990),
            "host_ts_minus_ext_ts=-10 kind=blur browser=chromium"
        );
        let line = message_line(&focus("zen", 1), 2);
        for secret in ["secret", "Secret", "Merger", "tok-", "example"] {
            assert!(!line.contains(secret), "{line}");
        }
    }

    #[test]
    fn summary_is_nearest_rank_with_zeros_when_empty_and_negatives_clamped() {
        let stats = Stats {
            latency_ms: (1..=20).collect(),
            ..Stats::default()
        };
        assert_eq!(
            summary(&stats),
            "messages=20 replayed=0 latency_ms_p50=10 latency_ms_p95=19\n"
        );
        assert_eq!(
            summary(&Stats::default()),
            "messages=0 replayed=0 latency_ms_p50=0 latency_ms_p95=0\n"
        );
        let skew = Stats {
            latency_ms: vec![-5, 30],
            ..Stats::default()
        };
        assert_eq!(
            summary(&skew),
            "messages=2 replayed=0 latency_ms_p50=0 latency_ms_p95=30\n"
        );
        let replayed = Stats {
            latency_ms: vec![7],
            replayed: 4,
            ..Stats::default()
        };
        assert_eq!(
            summary(&replayed),
            "messages=1 replayed=4 latency_ms_p50=7 latency_ms_p95=7\n"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn collect_stamps_each_message_on_receipt_and_stops_at_the_deadline() {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let incoming: BoxStream<'static, IpcEvent> = Box::pin(Rx(rx));
        tx.send(msg(focus("zen", 1_000))).await.unwrap();
        tx.send(msg(blur("zen", 1_000))).await.unwrap();
        let clock = std::sync::atomic::AtomicI64::new(1_030);
        let now = || clock.fetch_add(20, std::sync::atomic::Ordering::SeqCst);
        let mut out = Vec::new();
        let never: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(std::future::pending());
        let stats = collect(
            incoming,
            &now,
            Duration::from_secs(5),
            never,
            &mut out,
            &mut Vec::new(),
        )
        .await;
        assert_eq!(stats.latency_ms, vec![30, 50]);
        assert!(!stats.interrupted);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "host_ts_minus_ext_ts=30 kind=focus browser=zen\n\
             host_ts_minus_ext_ts=50 kind=blur browser=zen\n"
        );
        drop(tx);
    }

    #[tokio::test(start_paused = true)]
    async fn collect_ends_on_interrupt_and_says_so() {
        let (_tx, rx) = tokio::sync::mpsc::channel::<IpcEvent>(1);
        let incoming: BoxStream<'static, IpcEvent> = Box::pin(Rx(rx));
        let interrupt: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async {});
        let mut out = Vec::new();
        let stats = collect(
            incoming,
            &|| 0,
            Duration::from_secs(3600),
            interrupt,
            &mut out,
            &mut Vec::new(),
        )
        .await;
        assert!(stats.interrupted);
    }

    #[tokio::test(start_paused = true)]
    async fn the_buffered_messages_a_host_replays_on_connect_are_not_latencies() {
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let incoming: BoxStream<'static, IpcEvent> = Box::pin(Rx(rx));
        let connected = |conn, buffered| IpcEvent::Connected {
            conn,
            host: host("zen"),
            buffered,
        };
        tx.send(connected(1, 2)).await.unwrap();
        // Two replayed (old timestamps), then a live one.
        tx.send(IpcEvent::Message {
            conn: 1,
            message: focus("zen", 10),
        })
        .await
        .unwrap();
        tx.send(IpcEvent::Message {
            conn: 1,
            message: blur("zen", 20),
        })
        .await
        .unwrap();
        tx.send(IpcEvent::Message {
            conn: 1,
            message: focus("zen", 1_000),
        })
        .await
        .unwrap();
        // Another host without a buffer: live from its first message.
        tx.send(connected(2, 0)).await.unwrap();
        tx.send(IpcEvent::Message {
            conn: 2,
            message: blur("brave", 1_010),
        })
        .await
        .unwrap();
        tx.send(IpcEvent::Disconnected { conn: 1 }).await.unwrap();
        let now = || 1_040;
        let (mut out, mut notes) = (Vec::new(), Vec::new());
        let never: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(std::future::pending());
        let stats = collect(
            incoming,
            &now,
            Duration::from_secs(5),
            never,
            &mut out,
            &mut notes,
        )
        .await;
        assert_eq!(stats.latency_ms, vec![40, 30]);
        assert_eq!(stats.replayed, 2);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "replayed kind=focus browser=zen\n\
             replayed kind=blur browser=zen\n\
             host_ts_minus_ext_ts=40 kind=focus browser=zen\n\
             host_ts_minus_ext_ts=30 kind=blur browser=brave\n"
        );
        let notes = String::from_utf8(notes).unwrap();
        assert!(
            notes.contains("host connected: browser=zen replaying=2"),
            "{notes}"
        );
        assert!(notes.contains("host disconnected"), "{notes}");
        drop(tx);
    }

    fn msg(message: HostMessage) -> IpcEvent {
        IpcEvent::Message { conn: 1, message }
    }

    struct Rx(tokio::sync::mpsc::Receiver<IpcEvent>);
    impl futures_core::Stream for Rx {
        type Item = IpcEvent;
        fn poll_next(
            mut self: Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<IpcEvent>> {
            self.0.poll_recv(cx)
        }
    }
}
