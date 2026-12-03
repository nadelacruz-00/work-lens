//! Where WorkLens keeps its files on macOS.
//!
//! * Data (database, encrypted frames): `~/Library/Application Support/WorkLens`.
//! * Logs: `~/Library/Logs/WorkLens`, so Console.app lists them.
//! * The browser socket: `<data dir>/run/worklens/events.sock`. macOS has no
//!   per-user runtime dir like `XDG_RUNTIME_DIR`, and `$TMPDIR` is not
//!   guaranteed to match between the app and a host the browser starts.
//!
//! Tests and the dev scripts set `WORKLENS_DATA_DIR` (then logs go to its
//! `logs` subdirectory) and `WORKLENS_RUN_DIR`, so they never touch the real
//! directories. A relative or empty override is ignored.
//!
//! A Unix socket path is limited to 104 bytes on macOS. The default path is
//! about 70 bytes plus the user name, so a very long user name makes the
//! bind fail: the app then runs without the browser listener (a notice).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Overrides the data directory (absolute paths only).
pub const DATA_DIR_ENV: &str = "WORKLENS_DATA_DIR";
/// Overrides the directory that holds the `worklens/` socket directory.
pub const RUN_DIR_ENV: &str = "WORKLENS_RUN_DIR";

fn absolute(p: Option<&OsStr>) -> Option<PathBuf> {
    p.map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The data directory from an override and `HOME`; `None` without either.
pub fn data_dir_from(data_override: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    absolute(data_override).or_else(|| {
        absolute(home).map(|h| {
            h.join("Library")
                .join("Application Support")
                .join("WorkLens")
        })
    })
}

/// The log directory: `<override>/logs` with a data override, else
/// `~/Library/Logs/WorkLens`.
pub fn log_dir_from(data_override: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    match absolute(data_override) {
        Some(d) => Some(d.join("logs")),
        None => absolute(home).map(|h| h.join("Library").join("Logs").join("WorkLens")),
    }
}

/// The directory the socket directory lives in: the override, else
/// `<data dir>/run`.
pub fn run_dir_from(run_override: Option<&OsStr>, data_dir: Option<&Path>) -> Option<PathBuf> {
    absolute(run_override).or_else(|| data_dir.map(|d| d.join("run")))
}

/// [`data_dir_from`] with the real environment. Runtime entry points only.
pub fn data_dir() -> Option<PathBuf> {
    data_dir_from(
        std::env::var_os(DATA_DIR_ENV).as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

/// [`log_dir_from`] with the real environment. Runtime entry points only.
pub fn log_dir() -> Option<PathBuf> {
    log_dir_from(
        std::env::var_os(DATA_DIR_ENV).as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

/// [`run_dir_from`] with the real environment. Runtime entry points only.
pub fn run_dir() -> Option<PathBuf> {
    run_dir_from(
        std::env::var_os(RUN_DIR_ENV).as_deref(),
        data_dir().as_deref(),
    )
}

/// Creates `dir` and its missing parents. A directory this call creates is
/// 0700. An existing directory is left as it is: the socket code checks its
/// own `worklens/` directory.
pub fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(s: &str) -> Option<&OsStr> {
        Some(OsStr::new(s))
    }

    #[test]
    fn defaults_follow_the_macos_layout() {
        let home = os("/Users/u");
        assert_eq!(
            data_dir_from(None, home).unwrap(),
            Path::new("/Users/u/Library/Application Support/WorkLens")
        );
        assert_eq!(
            log_dir_from(None, home).unwrap(),
            Path::new("/Users/u/Library/Logs/WorkLens")
        );
        let data = data_dir_from(None, home);
        assert_eq!(
            run_dir_from(None, data.as_deref()).unwrap(),
            Path::new("/Users/u/Library/Application Support/WorkLens/run")
        );
    }

    #[test]
    fn absolute_overrides_win_and_keep_logs_inside() {
        let home = os("/Users/u");
        assert_eq!(
            data_dir_from(os("/tmp/d"), home).unwrap(),
            Path::new("/tmp/d")
        );
        assert_eq!(
            log_dir_from(os("/tmp/d"), home).unwrap(),
            Path::new("/tmp/d/logs")
        );
        assert_eq!(
            run_dir_from(os("/tmp/r"), Some(Path::new("/tmp/d"))).unwrap(),
            Path::new("/tmp/r")
        );
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_dir_creates_0700_directories() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("a/b");
        ensure_private_dir(&dir).unwrap();
        ensure_private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn relative_or_empty_values_are_ignored() {
        let home = os("/Users/u");
        for bad in ["", "rel"] {
            assert_eq!(data_dir_from(os(bad), home), data_dir_from(None, home));
            assert_eq!(log_dir_from(os(bad), home), log_dir_from(None, home));
            assert_eq!(data_dir_from(None, os(bad)), None);
            assert_eq!(log_dir_from(None, os(bad)), None);
        }
        assert_eq!(data_dir_from(None, None), None);
        assert_eq!(run_dir_from(os("rel"), None), None);
    }
}
