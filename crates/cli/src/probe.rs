//! `worklens probe gnome`: the manual live check of the GNOME capture path.
//!
//! Connects with `GnomePlatform`, captures the focused window 1.5 s after
//! each focus change and every 60 s, writes the JPEGs to a private directory
//! and prints one summary line, also on Ctrl-C (then exit 130). Hidden flags
//! drive the rest of the manual checklist: capture options, one window pick,
//! one tray status, and a line per event (kinds only). Linux-only (see
//! `main.rs`).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::future::Future;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use clap::{Args, Subcommand, ValueEnum};
use tokio::time::{Instant, MissedTickBehavior};
use worklens_core::BoxFuture;
use worklens_platform::{
    BoxStream, CaptureError, CaptureRequest, HiddenReason, LinkStatus, Platform, PlatformEvent,
    SessionSignal, TrayAction, TrayState,
};
use worklens_platform_linux_gnome::{BusTarget, GnomeConfig, GnomePlatform};

use crate::import_v1::Failure;

mod browser;

#[derive(Debug, Args)]
pub struct Probe {
    #[command(subcommand)]
    target: Target,
}

#[derive(Debug, Subcommand)]
enum Target {
    /// Capture through the WorkLens GNOME Shell extension and report timings.
    Gnome(Gnome),
    /// Listen for browser extension events and report their latency.
    Browser(browser::Browser),
}

#[derive(Debug, Args)]
pub struct Gnome {
    /// How long to run, in minutes.
    #[arg(long, required_unless_present = "duration_ms")]
    minutes: Option<u64>,
    /// Where to write the JPEGs (default `$XDG_RUNTIME_DIR/worklens-probe/`).
    #[arg(long)]
    out: Option<PathBuf>,
    // The flags below exist so the integration test can run the probe in
    // seconds against a private bus; production uses the defaults.
    /// Run for this many milliseconds instead of `--minutes`.
    #[arg(long, hide = true, conflicts_with = "minutes")]
    duration_ms: Option<u64>,
    /// Delay between a focus change and its capture.
    #[arg(long, hide = true, default_value_t = 1500)]
    focus_delay_ms: u64,
    /// Interval of the periodic capture.
    #[arg(long, hide = true, default_value_t = 60_000)]
    interval_ms: u64,
    /// D-Bus address to use instead of the session bus.
    #[arg(long, hide = true)]
    bus_address: Option<String>,
    /// Pair file to use instead of the default one.
    #[arg(long, hide = true)]
    pair_file: Option<PathBuf>,
    // The flags below drive the manual checklist (docs/probes/gnome-capture.md).
    /// Draw the cursor into every frame.
    #[arg(long, hide = true)]
    include_cursor: bool,
    /// Frame size in percent of the window (10..=100).
    #[arg(long, hide = true, default_value_t = 60,
          value_parser = clap::value_parser!(u32).range(10..=100))]
    scale: u32,
    /// JPEG quality (30..=95).
    #[arg(long, hide = true, default_value_t = 70,
          value_parser = clap::value_parser!(u32).range(30..=95))]
    quality: u32,
    /// Ask for one window pick at the start and print `pick <class>` (or
    /// `pick error <Kind>`); captures go on meanwhile and the run continues.
    #[arg(long, hide = true)]
    pick: bool,
    /// Set the panel status once at the start.
    #[arg(long, hide = true, value_enum)]
    status: Option<StatusArg>,
    /// Label for `--status recording` or `--status paused`.
    #[arg(long, hide = true, requires = "status")]
    label: Option<String>,
    /// Print one line per event and tray action: kinds only, never titles,
    /// classes or pids.
    #[arg(long, hide = true)]
    print_events: bool,
}

/// `--status` values; the panel states of `SetStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum StatusArg {
    Idle,
    Recording,
    Paused,
    Degraded,
}

impl StatusArg {
    /// The tray state; the label applies to recording and paused only.
    fn tray(self, label: Option<String>) -> TrayState {
        let label = label.unwrap_or_default();
        match self {
            Self::Idle => TrayState::Idle,
            Self::Recording => TrayState::Recording { label },
            Self::Paused => TrayState::Paused { label },
            Self::Degraded => TrayState::Degraded,
        }
    }
}

pub(super) fn fail(code: i32, message: impl std::fmt::Display) -> Failure {
    Failure {
        code,
        message: message.to_string(),
    }
}

pub fn run(args: Probe) -> Result<(), Failure> {
    match args.target {
        Target::Gnome(args) => run_gnome(args),
        Target::Browser(args) => browser::run(args),
    }
}

fn run_gnome(args: Gnome) -> Result<(), Failure> {
    let out = resolve_out(args.out, std::env::var_os("XDG_RUNTIME_DIR"))?;
    let duration = match (args.duration_ms, args.minutes) {
        (Some(ms), _) => Duration::from_millis(ms),
        (None, Some(m)) => Duration::from_secs(m.saturating_mul(60)),
        (None, None) => return Err(fail(2, "give --minutes")),
    };
    if duration.is_zero() {
        return Err(fail(
            2,
            "the run time must be positive: use --minutes 1 or more",
        ));
    }
    if args.interval_ms == 0 {
        return Err(fail(2, "the interval must be positive"));
    }
    let request = CaptureRequest::new(args.include_cursor, args.scale, args.quality)
        .map_err(|e| fail(2, e))?;
    let bus_name = match &args.bus_address {
        Some(address) => format!("the D-Bus bus at {address}"),
        None => "the session bus".to_owned(),
    };
    let config = GnomeConfig::new(
        match args.pair_file {
            Some(p) => p,
            None => worklens_platform_linux_gnome::default_pair_file_from_env()
                .ok_or_else(|| fail(2, "cannot find the pair file: set HOME or XDG_DATA_HOME"))?,
        },
        args.bus_address
            .map_or(BusTarget::Session, BusTarget::Address),
    );
    ensure_private_dir(&out)?;
    let cfg = ProbeConfig {
        duration,
        focus_delay: Duration::from_millis(args.focus_delay_ms),
        interval: Duration::from_millis(args.interval_ms),
        out,
        request,
        pick: args.pick,
        print_events: args.print_events,
    };
    let tray = args.status.map(|s| s.tray(args.label));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| fail(1, format!("cannot start the async runtime: {e}")))?;
    let stats = runtime.block_on(async {
        // Installed before connecting: from here on Ctrl-C ends the run
        // with the summary instead of killing the process.
        let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .map_err(|e| fail(1, format!("cannot handle Ctrl-C: {e}")))?;
        let interrupt = Box::pin(async move {
            sigint.recv().await;
        });
        let platform = GnomePlatform::connect(config)
            .await
            .map_err(|e| fail(1, format!("cannot connect to {bus_name}: {e}")))?;
        eprintln!("worklens: link status {:?}", platform.status());
        if let Some(tray) = &tray {
            if platform.set_tray(tray).await {
                eprintln!("worklens: panel status {} set", tray_name(tray));
            } else {
                eprintln!(
                    "worklens: panel status {} not set (no paired extension)",
                    tray_name(tray)
                );
            }
        }
        Ok::<_, Failure>(run_loop(&platform, &cfg, interrupt).await)
    })?;
    print!("{}", summary(&stats));
    if stats.interrupted {
        return Err(fail(130, "interrupted"));
    }
    match stats.aborted {
        Some(message) => Err(fail(1, message)),
        None => Ok(()),
    }
}

fn tray_name(state: &TrayState) -> &'static str {
    match state {
        TrayState::Idle => "idle",
        TrayState::Recording { .. } => "recording",
        TrayState::Paused { .. } => "paused",
        TrayState::Degraded => "degraded",
    }
}

/// One `--print-events` line: the kind of event, never a title, class or pid.
fn event_line(event: &PlatformEvent) -> String {
    match event {
        PlatformEvent::Focus(f) if f.hidden => {
            let reason = match f.hidden_reason {
                Some(HiddenReason::OwnApp) => "self",
                Some(HiddenReason::HiddenApp) => "app",
                Some(HiddenReason::NoClass) => "no_class",
                None => "unknown",
            };
            format!("event Focus hidden=true reason={reason}")
        }
        PlatformEvent::Focus(f) if f.wm_class.is_none() => "event Focus none".to_owned(),
        PlatformEvent::Focus(_) => "event Focus hidden=false".to_owned(),
        PlatformEvent::Session(s) => format!(
            "event Session {}",
            match s {
                SessionSignal::Locked => "Locked",
                SessionSignal::Unlocked => "Unlocked",
                SessionSignal::Idle => "Idle",
                SessionSignal::Active => "Active",
                SessionSignal::Sleep => "Sleep",
                SessionSignal::Wake => "Wake",
            }
        ),
        PlatformEvent::ExtensionGone => "event ExtensionGone".to_owned(),
        PlatformEvent::ExtensionBack => "event ExtensionBack".to_owned(),
        PlatformEvent::Link(LinkStatus::Paired) => "event Link Paired".to_owned(),
        PlatformEvent::Link(LinkStatus::NotPaired) => "event Link NotPaired".to_owned(),
        PlatformEvent::Link(LinkStatus::TooOld { need, found }) => {
            format!("event Link TooOld need={need} found={found}")
        }
    }
}

/// One `--print-events` line for a tray action.
fn tray_line(action: TrayAction) -> String {
    format!(
        "tray {}",
        match action {
            TrayAction::PauseResume => "PauseResume",
            TrayAction::StopSummarize => "StopSummarize",
            TrayAction::Open => "Open",
            TrayAction::Quit => "Quit",
        }
    )
}

/// The `--pick` line; the class is what the user picked.
fn pick_line(result: &Result<String, CaptureError>) -> String {
    match result {
        Ok(class) => format!("pick {class}"),
        Err(e) => format!("pick error {}", error_kind(e)),
    }
}

/// Timing of the probe loop; production values come from the CLI defaults.
#[derive(Debug, Clone)]
pub struct ProbeConfig {
    pub duration: Duration,
    /// Wait this long after the last focus change before capturing.
    pub focus_delay: Duration,
    /// Periodic capture interval.
    pub interval: Duration,
    pub out: PathBuf,
    /// Cursor, scale and quality of every capture.
    pub request: CaptureRequest,
    /// One window pick at the start, alongside the captures.
    pub pick: bool,
    /// Print a line per event and tray action.
    pub print_events: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Duration of each successful capture, in milliseconds.
    pub capture_ms: Vec<u64>,
    /// Failed captures by error kind.
    pub errors: BTreeMap<&'static str, u64>,
    /// `ExtensionGone` events seen.
    pub gone: u64,
    /// Set when the run stopped early; the summary is still printed.
    pub aborted: Option<String>,
    /// Ctrl-C ended the run; the summary is still printed.
    pub interrupted: bool,
}

/// Consecutive frame-write failures after which the run stops.
const MAX_WRITE_FAILURES: u32 = 3;

/// Counts the outcome of a frame write; `true` means stop the run.
fn record_write(
    stats: &mut Stats,
    consecutive: &mut u32,
    result: std::io::Result<()>,
    path: &Path,
) -> bool {
    match result {
        Ok(()) => {
            *consecutive = 0;
            false
        }
        Err(e) => {
            *stats.errors.entry("Write").or_default() += 1;
            *consecutive += 1;
            if *consecutive >= MAX_WRITE_FAILURES {
                stats.aborted = Some(format!(
                    "stopped after {MAX_WRITE_FAILURES} failed frame writes (last: {}: {e})",
                    path.display()
                ));
                true
            } else {
                false
            }
        }
    }
}

/// `$XDG_RUNTIME_DIR/worklens-probe`, or `--out`; exit 2 when neither exists.
fn resolve_out(
    out: Option<PathBuf>,
    xdg_runtime_dir: Option<OsString>,
) -> Result<PathBuf, Failure> {
    if let Some(out) = out {
        return Ok(out);
    }
    match xdg_runtime_dir.filter(|d| !d.is_empty()) {
        Some(dir) => Ok(Path::new(&dir).join("worklens-probe")),
        None => Err(fail(
            2,
            "XDG_RUNTIME_DIR is not set; pass --out <dir> to say where to write the frames",
        )),
    }
}

/// Makes `dir` usable for frames: the leaf is 0700, parents get default
/// modes. An existing leaf must be a real directory (not a symlink) owned by
/// us; if it is looser than 0700 it is tightened. Parents are never touched.
fn ensure_private_dir(dir: &Path) -> Result<(), Failure> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let io = |e: std::io::Error| fail(1, format!("cannot prepare {}: {e}", dir.display()));
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(fail(
                    2,
                    format!(
                        "{} is not a plain directory (symlink or file)",
                        dir.display()
                    ),
                ));
            }
            let me = std::fs::metadata("/proc/self").map_err(io)?.uid();
            if meta.uid() != me {
                return Err(fail(
                    2,
                    format!("{} is not owned by the current user", dir.display()),
                ));
            }
            if meta.permissions().mode() & 0o077 != 0 {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                    .map_err(io)?;
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent).map_err(io)?;
            }
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(dir)
                .map_err(io)
        }
        Err(e) => Err(io(e)),
    }
}

fn error_kind(err: &CaptureError) -> &'static str {
    match err {
        CaptureError::NoFocus => "NoFocus",
        CaptureError::Hidden => "Hidden",
        CaptureError::AccessDenied => "AccessDenied",
        CaptureError::NotPaired => "NotPaired",
        CaptureError::ExtensionGone => "ExtensionGone",
        CaptureError::ExtensionTooOld { .. } => "ExtensionTooOld",
        CaptureError::BadArgs(_) => "BadArgs",
        CaptureError::Timeout => "Timeout",
        CaptureError::Backend(_) => "Backend",
    }
}

/// Nearest-rank percentile of a sorted slice; 0 when empty.
fn percentile(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (pct * sorted.len()).div_ceil(100).max(1);
    sorted[rank - 1]
}

/// The summary line, then one `error.<Kind>=<n>` line per kind (sorted).
pub fn summary(stats: &Stats) -> String {
    let mut sorted = stats.capture_ms.clone();
    sorted.sort_unstable();
    let errors: u64 = stats.errors.values().sum();
    let mut out = format!(
        "frames={} capture_ms_p50={} capture_ms_p95={} errors={} gone={}\n",
        sorted.len(),
        percentile(&sorted, 50),
        percentile(&sorted, 95),
        errors,
        stats.gone
    );
    for (kind, n) in &stats.errors {
        out.push_str(&format!("error.{kind}={n}\n"));
    }
    out
}

async fn next_item<T>(stream: &mut BoxStream<'static, T>) -> Option<T> {
    std::future::poll_fn(|cx| futures_core::Stream::poll_next(Pin::new(&mut *stream), cx)).await
}

/// Waits for the deadline, or forever when there is none.
fn until(deadline: Option<Instant>) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    match deadline {
        Some(d) => Box::pin(tokio::time::sleep_until(d)),
        None => Box::pin(std::future::pending()),
    }
}

/// The pending `--pick`, or a future that never completes.
async fn pick_result(
    pick: &mut Option<BoxFuture<'_, Result<String, CaptureError>>>,
) -> Result<String, CaptureError> {
    match pick.as_mut() {
        Some(fut) => fut.await,
        None => std::future::pending().await,
    }
}

/// The probe loop: a capture `focus_delay` after the last focus change and
/// one every `interval`, until `duration` has passed or `interrupt`
/// completes. With `cfg.pick`, one window pick runs alongside.
pub async fn run_loop(
    platform: &dyn Platform,
    cfg: &ProbeConfig,
    interrupt: Pin<Box<dyn Future<Output = ()> + Send>>,
) -> Stats {
    let mut stats = Stats::default();
    let mut interrupt = interrupt;
    let mut events = platform.events();
    let mut events_open = true;
    let mut tray = platform.tray_actions();
    let mut tray_open = cfg.print_events;
    let mut pick = cfg.pick.then(|| platform.pick_window());
    let start = Instant::now();
    let end = start + cfg.duration;
    let mut periodic = tokio::time::interval_at(start + cfg.interval, cfg.interval);
    periodic.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut pending: Option<Instant> = None;
    // The window the last focus event named: each capture asks for it, so a
    // window focused since (event not yet seen) is refused, not captured.
    let mut target: Option<u64> = None;
    let mut attempts = 0u64;
    let mut write_failures = 0u32;
    loop {
        let capture = tokio::select! {
            () = tokio::time::sleep_until(end) => break,
            () = &mut interrupt => {
                stats.interrupted = true;
                break;
            }
            result = pick_result(&mut pick), if pick.is_some() => {
                pick = None;
                println!("{}", pick_line(&result));
                false
            }
            action = next_item(&mut tray), if tray_open => {
                match action {
                    Some(a) => println!("{}", tray_line(a)),
                    None => tray_open = false,
                }
                false
            }
            event = next_item(&mut events), if events_open => {
                if cfg.print_events && let Some(e) = &event {
                    println!("{}", event_line(e));
                }
                match event {
                    Some(PlatformEvent::Focus(f)) => {
                        target = f.window_id;
                        pending = Some(Instant::now() + cfg.focus_delay);
                    }
                    Some(PlatformEvent::ExtensionGone) => {
                        stats.gone += 1;
                        pending = None;
                    }
                    Some(_) => {}
                    None => events_open = false,
                }
                false
            }
            () = until(pending) => {
                pending = None;
                true
            }
            _ = periodic.tick() => true,
        };
        if !capture {
            continue;
        }
        let began = std::time::Instant::now();
        match platform
            .capture_focused(cfg.request.for_window(target))
            .await
        {
            Ok(frame) => {
                let ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
                attempts += 1;
                // Counter and time only: titles can name clients.
                let path = cfg
                    .out
                    .join(format!("frame-{attempts:05}-{}.jpg", frame.captured_at_ms));
                let written = write_private(&path, &frame.jpeg);
                let ok = written.is_ok();
                let stop = record_write(&mut stats, &mut write_failures, written, &path);
                if ok {
                    stats.capture_ms.push(ms);
                }
                if stop {
                    break;
                }
            }
            Err(err) => *stats.errors.entry(error_kind(&err)).or_default() += 1,
        }
    }
    stats
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_lines_carry_kinds_never_identity() {
        use worklens_platform::FocusEvent;
        let focus = |wm_class: Option<&str>, hidden, hidden_reason| {
            PlatformEvent::Focus(FocusEvent {
                wm_class: wm_class.map(str::to_owned),
                title: Some("Client Merger Plan".into()),
                pid: Some(4242),
                window_id: Some(17),
                hidden,
                hidden_reason,
                ts_ms: 1,
            })
        };
        let cases = [
            (
                focus(Some("org.example.Secret"), false, None),
                "event Focus hidden=false",
            ),
            (focus(None, false, None), "event Focus none"),
            (
                focus(None, true, Some(HiddenReason::NoClass)),
                "event Focus hidden=true reason=no_class",
            ),
            (
                focus(None, true, None),
                "event Focus hidden=true reason=unknown",
            ),
            (
                PlatformEvent::Session(SessionSignal::Idle),
                "event Session Idle",
            ),
            (PlatformEvent::ExtensionGone, "event ExtensionGone"),
            (
                PlatformEvent::Link(LinkStatus::TooOld { need: 1, found: 0 }),
                "event Link TooOld need=1 found=0",
            ),
        ];
        for (event, line) in cases {
            assert_eq!(event_line(&event), line);
        }
        assert_eq!(tray_line(TrayAction::StopSummarize), "tray StopSummarize");
        assert_eq!(pick_line(&Err(CaptureError::Timeout)), "pick error Timeout");
    }

    #[test]
    fn percentiles_are_nearest_rank() {
        let v: Vec<u64> = (1..=10).collect();
        assert_eq!(percentile(&v, 50), 5);
        assert_eq!(percentile(&v, 95), 10);
        assert_eq!(percentile(&[7], 50), 7);
        assert_eq!(percentile(&[7], 95), 7);
        assert_eq!(percentile(&[], 95), 0);
        let w: Vec<u64> = (1..=20).collect();
        assert_eq!(percentile(&w, 95), 19);
    }

    #[test]
    fn summary_has_the_documented_format_and_sorted_error_lines() {
        let mut stats = Stats {
            capture_ms: vec![30, 10, 20],
            gone: 2,
            ..Stats::default()
        };
        stats.errors.insert("Timeout", 1);
        stats.errors.insert("Hidden", 3);
        assert_eq!(
            summary(&stats),
            "frames=3 capture_ms_p50=20 capture_ms_p95=30 errors=4 gone=2\n\
             error.Hidden=3\nerror.Timeout=1\n"
        );
        assert_eq!(
            summary(&Stats::default()),
            "frames=0 capture_ms_p50=0 capture_ms_p95=0 errors=0 gone=0\n"
        );
    }

    #[test]
    fn out_dir_comes_from_the_flag_or_the_runtime_dir() {
        assert_eq!(
            resolve_out(Some("/x".into()), None).unwrap(),
            PathBuf::from("/x")
        );
        assert_eq!(
            resolve_out(None, Some("/run/user/1".into())).unwrap(),
            PathBuf::from("/run/user/1/worklens-probe")
        );
        assert_eq!(resolve_out(None, None).unwrap_err().code, 2);
        assert_eq!(resolve_out(None, Some("".into())).unwrap_err().code, 2);
    }

    #[test]
    fn write_failures_are_counted_and_only_the_third_in_a_row_stops() {
        let mut stats = Stats::default();
        let mut n = 0;
        let p = Path::new("/x/frame.jpg");
        let bad = || Err(std::io::Error::other("disk full"));
        assert!(!record_write(&mut stats, &mut n, bad(), p));
        assert!(!record_write(&mut stats, &mut n, bad(), p));
        // A success resets the streak.
        assert!(!record_write(&mut stats, &mut n, Ok(()), p));
        assert!(!record_write(&mut stats, &mut n, bad(), p));
        assert!(!record_write(&mut stats, &mut n, bad(), p));
        assert!(stats.aborted.is_none());
        assert!(record_write(&mut stats, &mut n, bad(), p));
        assert_eq!(stats.errors["Write"], 5);
        assert!(stats.aborted.unwrap().contains("disk full"));
    }

    #[test]
    fn private_dir_is_created_0700_with_default_parents() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("a/b/frames");
        ensure_private_dir(&dir).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_ne!(
            mode(&t.path().join("a")),
            0o700,
            "parents keep default modes"
        );
    }

    #[test]
    fn a_loose_existing_dir_is_tightened_but_its_parent_is_not() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let set =
            |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = t.path().join("frames");
        std::fs::create_dir(&dir).unwrap();
        set(t.path(), 0o755);
        set(&dir, 0o755);
        ensure_private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(t.path()), 0o755);
    }

    #[test]
    fn a_symlink_or_file_in_place_of_the_dir_is_refused_with_exit_2() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = t.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(ensure_private_dir(&link).unwrap_err().code, 2);
        let file = t.path().join("file");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(ensure_private_dir(&file).unwrap_err().code, 2);
    }
}
