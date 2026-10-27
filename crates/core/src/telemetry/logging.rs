//! The JSON log subscriber, its daily file and the 7-file pruning.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tracing::Dispatch;
use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{Layer, Registry};

use super::redact::RedactingWriter;
use super::ring::RingLayer;

const PREFIX: &str = "worklens-";
const SUFFIX: &str = ".json";
/// Log files kept.
pub const KEEP_DAYS: usize = 7;

/// `<data dir>/worklens/logs`, the data dir being an absolute
/// `XDG_DATA_HOME` or else `~/.local/share` (as the app's database dir is).
pub fn default_log_dir_from(
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Option<PathBuf> {
    let xdg = xdg_data_home.map(Path::new).filter(|p| p.is_absolute());
    let base = match xdg {
        Some(p) => p.to_owned(),
        None => Path::new(home.filter(|h| !h.is_empty())?).join(".local/share"),
    };
    Some(base.join("worklens/logs"))
}

/// The log directory from the environment. Runtime entry points only:
/// tests pass a temp dir.
pub fn default_log_dir() -> Option<PathBuf> {
    default_log_dir_from(
        std::env::var_os("XDG_DATA_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn file_name_for(day: chrono::NaiveDate) -> String {
    format!("{PREFIX}{}{SUFFIX}", day.format("%Y-%m-%d"))
}

/// True for `worklens-YYYY-MM-DD.json` exactly.
fn is_log_name(name: &str) -> bool {
    let Some(date) = name
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(SUFFIX))
    else {
        return false;
    };
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok() && date.len() == 10
}

/// Deletes all but the newest `keep` log files (by the date in the name) in
/// `dir`; other files are left alone. Returns the number deleted.
pub fn prune_logs(dir: &Path, keep: usize) -> io::Result<usize> {
    let mut names: Vec<String> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_log_name(n))
        .collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    let mut removed = 0;
    for name in names.into_iter().skip(keep) {
        if fs::remove_file(dir.join(&name)).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Appends to today's file, switching file when the local date changes.
struct DailyFile {
    dir: PathBuf,
    keep: usize,
    day: chrono::NaiveDate,
    file: File,
}

impl DailyFile {
    fn open(dir: &Path, keep: usize) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let day = chrono::Local::now().date_naive();
        let file = Self::open_day(dir, day)?;
        Ok(Self {
            dir: dir.to_owned(),
            keep,
            day,
            file,
        })
    }

    fn open_day(dir: &Path, day: chrono::NaiveDate) -> io::Result<File> {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(file_name_for(day)))
    }
}

impl Write for DailyFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let today = chrono::Local::now().date_naive();
        if today != self.day {
            self.file = Self::open_day(&self.dir, today)?;
            self.day = today;
            let _ = prune_logs(&self.dir, self.keep);
        }
        self.file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Keeps the log writer thread alive; dropping it flushes the file.
pub struct LogGuard {
    dispatch: Dispatch,
    _worker: WorkerGuard,
}

impl LogGuard {
    /// The subscriber, for tests that scope it to a closure.
    pub fn dispatch(&self) -> &Dispatch {
        &self.dispatch
    }
}

/// Builds the subscriber writing into `dir` (created if absent), pruning old
/// files first, without installing it.
pub fn open_logs(dir: &Path, keep_days: usize) -> io::Result<LogGuard> {
    // Today's file exists before pruning, so `keep_days` files stay in all.
    let file = DailyFile::open(dir, keep_days)?;
    prune_logs(dir, keep_days)?;
    let (writer, worker): (NonBlocking, WorkerGuard) = tracing_appender::non_blocking(file);
    let fmt = tracing_subscriber::fmt::layer()
        .json()
        .with_ansi(false)
        .with_writer(RedactingWriter(writer));
    let subscriber = Registry::default()
        .with(fmt.with_filter(LevelFilter::INFO))
        .with(RingLayer.with_filter(LevelFilter::WARN));
    Ok(LogGuard {
        dispatch: Dispatch::new(subscriber),
        _worker: worker,
    })
}

/// Installs the JSON subscriber for the process, writing into `dir`. Call
/// once from an entry point, with [`default_log_dir`] at runtime; keep the
/// guard alive until exit. Errors when a global subscriber is already set.
pub fn init_logging(dir: &Path, keep_days: usize) -> io::Result<LogGuard> {
    let guard = open_logs(dir, keep_days)?;
    tracing::dispatcher::set_global_default(guard.dispatch.clone())
        .map_err(|e| io::Error::other(e.to_string()))?;
    Ok(guard)
}
