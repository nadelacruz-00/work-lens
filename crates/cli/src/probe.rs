//! `worklens probe gnome`: the manual live check of the GNOME capture path.
//!
//! Connects with `GnomePlatform`, captures the focused window 1.5 s after
//! each focus change and every 60 s, writes the JPEGs to a private directory
//! and prints one summary line. Linux-only (see `main.rs`).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::future::Future;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use clap::{Args, Subcommand};
use tokio::time::{Instant, MissedTickBehavior};
use worklens_platform::{CaptureError, CaptureRequest, Platform, PlatformEvent};
use worklens_platform_linux_gnome::{BusTarget, GnomeConfig, GnomePlatform};

use crate::import_v1::Failure;

#[derive(Debug, Args)]
pub struct Probe {
    #[command(subcommand)]
    target: Target,
}

#[derive(Debug, Subcommand)]
enum Target {
    /// Capture through the WorkLens GNOME Shell extension and report timings.
    Gnome(Gnome),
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
}

fn fail(code: i32, message: impl std::fmt::Display) -> Failure {
    Failure {
        code,
        message: message.to_string(),
    }
}

pub fn run(args: Probe) -> Result<(), Failure> {
    let Target::Gnome(args) = args.target;
    let out = resolve_out(args.out, std::env::var_os("XDG_RUNTIME_DIR"))?;
    let duration = match (args.duration_ms, args.minutes) {
        (Some(ms), _) => Duration::from_millis(ms),
        (None, Some(m)) => Duration::from_secs(m.saturating_mul(60)),
        (None, None) => return Err(fail(2, "give --minutes")),
    };
    if args.interval_ms == 0 {
        return Err(fail(2, "the interval must be positive"));
    }
    let config = GnomeConfig {
        pair_file: match args.pair_file {
            Some(p) => p,
            None => worklens_platform_linux_gnome::default_pair_file_from_env()
                .ok_or_else(|| fail(2, "cannot find the pair file: set HOME or XDG_DATA_HOME"))?,
        },
        bus: args
            .bus_address
            .map_or(BusTarget::Session, BusTarget::Address),
    };
    create_private_dir(&out)?;
    let cfg = ProbeConfig {
        duration,
        focus_delay: Duration::from_millis(args.focus_delay_ms),
        interval: Duration::from_millis(args.interval_ms),
        out,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| fail(1, format!("cannot start the async runtime: {e}")))?;
    let stats = runtime.block_on(async {
        let platform = GnomePlatform::connect(config)
            .await
            .map_err(|e| fail(1, format!("cannot connect to the session bus: {e}")))?;
        eprintln!("worklens: link status {:?}", platform.status());
        run_loop(&platform, &cfg).await
    })?;
    print!("{}", summary(&stats));
    Ok(())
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
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Duration of each successful capture, in milliseconds.
    pub capture_ms: Vec<u64>,
    /// Failed captures by error kind.
    pub errors: BTreeMap<&'static str, u64>,
    /// `ExtensionGone` events seen.
    pub gone: u64,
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

fn create_private_dir(dir: &Path) -> Result<(), Failure> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| fail(1, format!("cannot create {}: {e}", dir.display())))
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

async fn next_event(
    events: &mut worklens_platform::BoxStream<'static, PlatformEvent>,
) -> Option<PlatformEvent> {
    std::future::poll_fn(|cx| futures_core::Stream::poll_next(Pin::new(&mut *events), cx)).await
}

/// Waits for the deadline, or forever when there is none.
fn until(deadline: Option<Instant>) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    match deadline {
        Some(d) => Box::pin(tokio::time::sleep_until(d)),
        None => Box::pin(std::future::pending()),
    }
}

/// The probe loop: a capture `focus_delay` after the last focus change and
/// one every `interval`, until `duration` has passed.
pub async fn run_loop(platform: &dyn Platform, cfg: &ProbeConfig) -> Result<Stats, Failure> {
    let mut stats = Stats::default();
    let mut events = platform.events();
    let mut events_open = true;
    let start = Instant::now();
    let end = start + cfg.duration;
    let mut periodic = tokio::time::interval_at(start + cfg.interval, cfg.interval);
    periodic.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut pending: Option<Instant> = None;
    let mut written = 0u64;
    loop {
        let capture = tokio::select! {
            () = tokio::time::sleep_until(end) => break,
            event = next_event(&mut events), if events_open => {
                match event {
                    Some(PlatformEvent::Focus(_)) => pending = Some(Instant::now() + cfg.focus_delay),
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
        match platform.capture_focused(CaptureRequest::default()).await {
            Ok(frame) => {
                let ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
                written += 1;
                // Counter and time only: titles can name clients.
                let path = cfg
                    .out
                    .join(format!("frame-{written:05}-{}.jpg", frame.captured_at_ms));
                write_private(&path, &frame.jpeg)
                    .map_err(|e| fail(1, format!("cannot write {}: {e}", path.display())))?;
                stats.capture_ms.push(ms);
            }
            Err(err) => *stats.errors.entry(error_kind(&err)).or_default() += 1,
        }
    }
    Ok(stats)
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
}
