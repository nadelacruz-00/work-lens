//! `worklens doctor [--offline] [--bundle <zip>]`: one line per check,
//! `ok|warn|fail <name>: <detail>`; exit 0 unless a check is `fail`.
//!
//! Every check reads a path or a probe it is given, so tests run them
//! against temp dirs and fakes; only `run` looks at the real environment.
//! The doctor is read-only: it never creates, repairs, pairs or migrates
//! anything. The extension is only asked `GetInfo` (no `Pair`), the pair file
//! is only inspected, the IPC socket is only stat'ed, the database is opened
//! read-only, and the keystore check opens the default collection without
//! reading any secret. Pairing itself is therefore not checked.
//!
//! Severity: `fail` is something that breaks WorkLens where it is installed.
//! Parts of the environment that may simply not exist (no GNOME extension or
//! bus, no browser helper, app not running, no database yet) are `warn`, and
//! with `--offline` (the release smoke in a bare container) the extension and
//! bus are `warn` even when absent. An extension that is present but too old
//! is always `fail`; so is a pair file that is not 0600.

use std::fmt;
use std::io::ErrorKind;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Args;
use worklens_core::browser_protocol::socket_path;
use worklens_core::diagnostics::{self, BundleSources};
use worklens_core::settings::{self, AppSettings};
use worklens_core::store::{SCHEMA_VERSION, read_user_version};
use worklens_platform_linux_gnome::protocol::INTERFACE_VERSION;
use worklens_platform_linux_gnome::{
    BusTarget, ExtensionProbeResult, PairFileState, SecretServiceKeystore, inspect_pair_file,
    probe_extension,
};

use crate::browser_host::install;
use crate::import_v1::Failure;

#[derive(Debug, Args)]
pub struct Doctor {
    /// Skip the keystore check, and report a missing extension or bus as a
    /// warning (for containers and CI).
    #[arg(long)]
    offline: bool,
    /// Also write a diagnostics zip (last 7 logs, settings, versions, this output).
    #[arg(long, value_name = "ZIP")]
    bundle: Option<PathBuf>,
    /// Treat this directory as the home directory (browser manifests).
    #[arg(long)]
    home: Option<PathBuf>,
    /// WorkLens data directory (default `$XDG_DATA_HOME/worklens`).
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Log directory (default `<data dir>/logs`).
    #[arg(long)]
    log_dir: Option<PathBuf>,
    /// Runtime directory holding `worklens/events.sock` (default `$XDG_RUNTIME_DIR`).
    #[arg(long)]
    runtime_dir: Option<PathBuf>,
    /// The extension's pair file (default under `$XDG_DATA_HOME`).
    #[arg(long)]
    pair_file: Option<PathBuf>,
    /// Use the D-Bus bus at this address instead of the session bus.
    #[arg(long)]
    bus_address: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub status: Status,
    pub name: &'static str,
    pub detail: String,
}

impl Check {
    fn new(status: Status, name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            name,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let word = match self.status {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "fail",
        };
        write!(f, "{word} {}: {}", self.name, self.detail)
    }
}

/// What the doctor found of the GNOME extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionState {
    /// The bus itself could not be reached.
    BusUnreachable(String),
    /// On the bus, but no extension owns the WorkLens name.
    Absent,
    TooOld {
        found: u32,
    },
    /// Present and new enough (pairing is not checked).
    Present {
        interface: u32,
    },
}

/// Looks for the extension (a fake in tests, the D-Bus client in `run`).
pub trait ExtensionProbe {
    async fn probe(&self) -> ExtensionState;
}

/// The real probe: a read-only `GetInfo` on the chosen bus.
pub struct BusProbe {
    pub bus: BusTarget,
}

impl ExtensionProbe for BusProbe {
    async fn probe(&self) -> ExtensionState {
        match probe_extension(&self.bus).await {
            ExtensionProbeResult::BusUnreachable(why) => ExtensionState::BusUnreachable(why),
            ExtensionProbeResult::Absent => ExtensionState::Absent,
            ExtensionProbeResult::TooOld { found } => ExtensionState::TooOld { found },
            ExtensionProbeResult::Present { interface } => ExtensionState::Present { interface },
        }
    }
}

/// Whether the keystore can be used (a fake in tests).
pub trait KeystoreProbe {
    /// `Err` is a message for people; it never holds a secret.
    async fn check(&self) -> Result<(), String>;
}

impl KeystoreProbe for SecretServiceKeystore {
    async fn check(&self) -> Result<(), String> {
        self.check_available().await.map_err(|e| e.to_string())
    }
}

/// Where the checks look.
pub struct Paths {
    /// `None` when HOME is unknown: the checks that need it warn.
    pub home: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub runtime_dir: Option<PathBuf>,
    pub pair_file: Option<PathBuf>,
}

/// A missing piece of the environment: `warn` offline, `fail` otherwise.
fn absent(offline: bool) -> Status {
    if offline { Status::Warn } else { Status::Fail }
}

pub async fn check_extension(probe: &impl ExtensionProbe, offline: bool) -> Check {
    let name = "extension";
    match probe.probe().await {
        ExtensionState::BusUnreachable(why) => Check::new(
            absent(offline),
            name,
            format!("session bus unreachable: {why}"),
        ),
        ExtensionState::Absent => Check::new(
            absent(offline),
            name,
            "the WorkLens GNOME extension is not on the bus (install and enable it)",
        ),
        ExtensionState::TooOld { found } => Check::new(
            Status::Fail,
            name,
            format!(
                "interface {found} is older than the {INTERFACE_VERSION} this WorkLens needs; update the extension"
            ),
        ),
        ExtensionState::Present { interface } => Check::new(
            Status::Ok,
            name,
            format!("present, interface {interface} (pairing is not checked)"),
        ),
    }
}

pub fn check_pair_file(path: Option<&Path>) -> Check {
    let name = "pair-file";
    let Some(path) = path else {
        return Check::new(
            Status::Warn,
            name,
            "no location (set HOME or XDG_DATA_HOME)",
        );
    };
    match inspect_pair_file(path) {
        Err(e) => Check::new(
            Status::Fail,
            name,
            format!("cannot read {}: {e}", path.display()),
        ),
        Ok(PairFileState::Missing) => Check::new(
            Status::Warn,
            name,
            format!(
                "{} does not exist yet (WorkLens creates it)",
                path.display()
            ),
        ),
        Ok(PairFileState::NotRegular) => Check::new(
            Status::Fail,
            name,
            format!("{} is not a regular file", path.display()),
        ),
        Ok(PairFileState::BadMode(mode)) => Check::new(
            Status::Fail,
            name,
            format!(
                "mode {mode:04o}, expected 0600 (chmod 600 {})",
                path.display()
            ),
        ),
        Ok(PairFileState::BadToken) => Check::new(
            Status::Warn,
            name,
            "mode 0600 but the token is malformed (WorkLens replaces it)",
        ),
        Ok(PairFileState::Good) => Check::new(Status::Ok, name, "mode 0600, token well-formed"),
    }
}

pub async fn check_keystore(keystore: &impl KeystoreProbe, offline: bool) -> Check {
    let name = "keystore";
    if offline {
        return Check::new(Status::Ok, name, "skipped (--offline)");
    }
    match keystore.check().await {
        Ok(()) => Check::new(Status::Ok, name, "reachable and unlocked"),
        Err(e) => Check::new(
            Status::Fail,
            name,
            format!("{e} (a locked keyring fails this check: unlock it)"),
        ),
    }
}

pub fn check_browser_host(home: &Path, app_version: &str) -> Check {
    check_browser_host_within(home, app_version, install::HOST_VERSION_TIMEOUT)
}

/// [`check_browser_host`] giving the installed host `timeout` to answer
/// `--version`; a host that does not answer is a `warn`.
pub fn check_browser_host_within(home: &Path, app_version: &str, timeout: Duration) -> Check {
    let name = "browser-host";
    let (lines, host) = install::status_within(home, app_version, timeout);
    if host == install::HostVersion::TimedOut {
        return Check::new(
            Status::Warn,
            name,
            format!(
                "the installed host did not answer --version within {} s",
                timeout.as_secs_f32()
            ),
        );
    }
    if lines.is_empty() {
        return Check::new(Status::Warn, name, "no supported browser found");
    }
    let detail = lines
        .iter()
        .map(|l| format!("{}: {}", l.family, l.state))
        .collect::<Vec<_>>()
        .join("; ");
    let status = if lines.iter().all(|l| l.code == "installed") {
        Status::Ok
    } else {
        Status::Warn
    };
    Check::new(status, name, detail)
}

pub fn check_ipc_socket(runtime_dir: Option<&Path>) -> Check {
    let name = "ipc-socket";
    let Some(runtime_dir) = runtime_dir else {
        return Check::new(Status::Warn, name, "XDG_RUNTIME_DIR is not set");
    };
    let path = socket_path(runtime_dir);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            Check::new(Status::Warn, name, "no socket (WorkLens is not running)")
        }
        Err(e) => Check::new(
            Status::Fail,
            name,
            format!("cannot read {}: {e}", path.display()),
        ),
        Ok(meta) if !meta.file_type().is_socket() => Check::new(
            Status::Fail,
            name,
            format!("{} exists but is not a socket", path.display()),
        ),
        Ok(_) => Check::new(
            Status::Ok,
            name,
            "socket present (not connected to; a leftover socket from a closed app also shows here)",
        ),
    }
}

pub fn check_schema(db: &Path) -> Check {
    let name = "database";
    if !db.is_file() {
        return Check::new(
            Status::Warn,
            name,
            format!("{} does not exist yet", db.display()),
        );
    }
    match read_user_version(db) {
        Ok(v) if v == SCHEMA_VERSION => Check::new(Status::Ok, name, format!("schema {v}")),
        Ok(v) if v < SCHEMA_VERSION => Check::new(
            Status::Warn,
            name,
            format!("schema {v}, will migrate to {SCHEMA_VERSION} at launch"),
        ),
        Ok(v) => Check::new(
            Status::Fail,
            name,
            format!("schema {v} is newer than this WorkLens ({SCHEMA_VERSION}); update WorkLens"),
        ),
        Err(e) => Check::new(
            Status::Fail,
            name,
            format!("cannot read {}: {e}", db.display()),
        ),
    }
}

/// All checks, in output order.
pub async fn run_checks(
    probe: &impl ExtensionProbe,
    keystore: &impl KeystoreProbe,
    paths: &Paths,
    offline: bool,
    app_version: &str,
) -> Vec<Check> {
    vec![
        check_extension(probe, offline).await,
        check_pair_file(paths.pair_file.as_deref()),
        check_keystore(keystore, offline).await,
        match &paths.home {
            Some(home) => check_browser_host(home, app_version),
            None => Check::new(Status::Warn, "browser-host", "HOME is not set"),
        },
        check_ipc_socket(paths.runtime_dir.as_deref()),
        match &paths.data_dir {
            Some(dir) => check_schema(&dir.join("worklens.db")),
            None => Check::new(
                Status::Warn,
                "database",
                "no data directory (HOME is not set)",
            ),
        },
    ]
}

pub fn render(checks: &[Check]) -> String {
    checks.iter().map(|c| format!("{c}\n")).collect()
}

fn absolute_env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// Settings for the bundle, read from the database without touching it; the
/// reason when they cannot be read.
fn bundle_settings(db: Option<&Path>) -> Result<AppSettings, String> {
    let db = db.filter(|p| p.is_file()).ok_or("no database yet")?;
    settings::load_read_only(db).map_err(|e| e.to_string())
}

pub fn run(args: Doctor) -> Result<(), Failure> {
    let fail = |message: String| Failure { code: 1, message };
    let home = args.home.or_else(|| absolute_env("HOME"));
    let xdg_data = std::env::var_os("XDG_DATA_HOME");
    let data_dir = args.data_dir.clone().or_else(|| {
        absolute_env("XDG_DATA_HOME")
            .map(|d| d.join("worklens"))
            .or_else(|| home.as_ref().map(|h| h.join(".local/share/worklens")))
    });
    let log_dir = args
        .log_dir
        .or_else(|| args.data_dir.as_ref().map(|d| d.join("logs")))
        .or_else(|| {
            worklens_core::telemetry::default_log_dir_from(
                xdg_data.as_deref(),
                home.as_deref().map(Path::as_os_str),
            )
        })
        .unwrap_or_default();
    let pair_file = args.pair_file.or_else(|| {
        worklens_platform_linux_gnome::default_pair_file(
            xdg_data.as_deref(),
            home.as_deref().map(Path::as_os_str),
        )
    });
    let paths = Paths {
        home,
        data_dir,
        runtime_dir: args.runtime_dir.or_else(|| absolute_env("XDG_RUNTIME_DIR")),
        pair_file,
    };
    let bus = args
        .bus_address
        .map_or(BusTarget::Session, BusTarget::Address);
    let app_version = env!("CARGO_PKG_VERSION");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| fail(format!("cannot start the async runtime: {e}")))?;
    let checks = runtime.block_on(run_checks(
        &BusProbe { bus },
        &SecretServiceKeystore::new(),
        &paths,
        args.offline,
        app_version,
    ));
    let text = render(&checks);
    print!("{text}");
    if let Some(zip) = args.bundle {
        let db = paths.data_dir.as_ref().map(|d| d.join("worklens.db"));
        let settings = bundle_settings(db.as_deref());
        diagnostics::bundle(
            &zip,
            &BundleSources {
                log_dir: &log_dir,
                settings: settings.as_ref().map_err(String::as_str),
                app_version,
                extension_interface: INTERFACE_VERSION,
                doctor_output: &text,
            },
        )
        .map_err(|e| fail(format!("{}: {e}", zip.display())))?;
        println!("bundle: {}", zip.display());
    }
    let failed = checks.iter().filter(|c| c.status == Status::Fail).count();
    if failed > 0 {
        return Err(fail(format!("{failed} check(s) failed")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use worklens_core::store::Store;

    struct Fake(ExtensionState);

    impl ExtensionProbe for Fake {
        async fn probe(&self) -> ExtensionState {
            self.0.clone()
        }
    }

    /// A keystore probe with a fixed answer; it holds a canary "secret" that
    /// the check has no way to reach.
    struct FakeKeystore(Result<(), String>);

    impl KeystoreProbe for FakeKeystore {
        async fn check(&self) -> Result<(), String> {
            self.0.clone()
        }
    }

    fn status_of(c: &Check) -> Status {
        c.status
    }

    fn pair_file(dir: &Path, mode: u32) -> PathBuf {
        let p = dir.join("pair");
        std::fs::write(&p, "ab".repeat(32)).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    #[tokio::test]
    async fn extension_states_map_to_statuses_online_and_offline() {
        use ExtensionState::*;
        let cases = [
            (Present { interface: 2 }, Status::Ok, Status::Ok),
            (Absent, Status::Fail, Status::Warn),
            (BusUnreachable("no bus".into()), Status::Fail, Status::Warn),
            (TooOld { found: 1 }, Status::Fail, Status::Fail),
        ];
        for (state, online, offline) in cases {
            let on = check_extension(&Fake(state.clone()), false).await;
            let off = check_extension(&Fake(state.clone()), true).await;
            assert_eq!(status_of(&on), online, "{state:?} online");
            assert_eq!(status_of(&off), offline, "{state:?} offline");
        }
        let c = check_extension(&Fake(TooOld { found: 1 }), false).await;
        assert!(c.detail.contains(&INTERFACE_VERSION.to_string()), "{c}");
    }

    #[test]
    fn pair_file_is_inspected_never_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let good = pair_file(dir.path(), 0o600);
        let ok = check_pair_file(Some(&good));
        assert_eq!(ok.status, Status::Ok, "{ok}");
        let bad = check_pair_file(Some(&pair_file(dir.path(), 0o644)));
        assert_eq!(bad.status, Status::Fail, "{bad}");
        assert!(bad.detail.contains("0644"), "{bad}");
        // Still 0644: the check did not tighten it.
        let mode = std::fs::metadata(&good).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);

        std::fs::write(&good, "short").unwrap();
        std::fs::set_permissions(&good, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(check_pair_file(Some(&good)).status, Status::Warn);
        assert_eq!(std::fs::read_to_string(&good).unwrap(), "short");

        let missing = dir.path().join("sub/nope");
        assert_eq!(check_pair_file(Some(&missing)).status, Status::Warn);
        assert!(!missing.exists() && !missing.parent().unwrap().exists());
        assert_eq!(check_pair_file(None).status, Status::Warn);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert_eq!(check_pair_file(Some(&link)).status, Status::Fail);
    }

    #[tokio::test]
    async fn keystore_is_skipped_offline_and_a_locked_one_fails_online() {
        // A failing probe would fail the check if it were consulted.
        let c = check_keystore(&FakeKeystore(Err("locked".into())), true).await;
        assert_eq!(c.status, Status::Ok);
        assert!(c.detail.contains("skipped"), "{c}");
        let down =
            check_keystore(&FakeKeystore(Err("secret service is locked".into())), false).await;
        assert_eq!(down.status, Status::Fail, "{down}");
        assert!(down.detail.contains("locked keyring"), "{down}");
        let up = check_keystore(&FakeKeystore(Ok(())), false).await;
        assert_eq!(up.status, Status::Ok, "{up}");
    }

    #[test]
    fn browser_host_reports_missing_and_installed() {
        let home = tempfile::tempdir().unwrap();
        let none = check_browser_host(home.path(), "9.9.9");
        assert_eq!(none.status, Status::Warn, "{none}");
        assert!(none.detail.contains("no supported browser"), "{none}");

        std::fs::create_dir_all(home.path().join(".config/chromium")).unwrap();
        let missing = check_browser_host(home.path(), "9.9.9");
        assert_eq!(missing.status, Status::Warn, "{missing}");
        assert!(missing.detail.contains("chromium: missing"), "{missing}");

        let stub = home.path().join("stub");
        std::fs::write(&stub, "#!/bin/sh\necho \"worklens 9.9.9\"\n").unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        install::install(home.path(), &stub, false).unwrap();
        let ok = check_browser_host(home.path(), "9.9.9");
        assert_eq!(ok.status, Status::Ok, "{ok}");
        let old = check_browser_host(home.path(), "10.0.0");
        assert_eq!(old.status, Status::Warn, "{old}");
        assert!(old.detail.contains("outdated"), "{old}");
    }

    #[test]
    fn a_host_that_never_answers_version_warns_after_the_timeout() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".config/chromium")).unwrap();
        let stub = home.path().join("stub");
        std::fs::write(&stub, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        install::install(home.path(), &stub, false).unwrap();
        let started = std::time::Instant::now();
        let hung =
            check_browser_host_within(home.path(), "9.9.9", std::time::Duration::from_millis(300));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(hung.status, Status::Warn, "{hung}");
        assert!(hung.detail.contains("did not answer"), "{hung}");
    }

    #[test]
    fn ipc_socket_states() {
        let run = tempfile::tempdir().unwrap();
        assert_eq!(check_ipc_socket(None).status, Status::Warn);
        assert_eq!(check_ipc_socket(Some(run.path())).status, Status::Warn);

        let sock = socket_path(run.path());
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        std::fs::write(&sock, "not a socket").unwrap();
        let wrong = check_ipc_socket(Some(run.path()));
        assert_eq!(wrong.status, Status::Fail, "{wrong}");
        std::fs::remove_file(&sock).unwrap();

        let listener = UnixListener::bind(&sock).unwrap();
        let live = check_ipc_socket(Some(run.path()));
        assert_eq!(live.status, Status::Ok, "{live}");
        // Stat only: no connection is made to the listener.
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err(), "the check connected");
        drop(listener); // the socket file stays behind
        assert_eq!(check_ipc_socket(Some(run.path())).status, Status::Ok);
    }

    #[test]
    fn schema_is_compared_with_the_build() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("worklens.db");
        assert_eq!(check_schema(&db).status, Status::Warn);
        drop(Store::open(&db).unwrap());
        let ok = check_schema(&db);
        assert_eq!(ok.status, Status::Ok, "{ok}");
        assert!(ok.detail.contains(&SCHEMA_VERSION.to_string()));
        let set = |v: i64| {
            let c = rusqlite::Connection::open(&db).unwrap();
            c.pragma_update(None, "user_version", v).unwrap();
        };
        set(SCHEMA_VERSION - 1);
        assert_eq!(check_schema(&db).status, Status::Warn);
        set(SCHEMA_VERSION + 1);
        let new = check_schema(&db);
        assert_eq!(new.status, Status::Fail, "{new}");
        // The check never migrates.
        assert_eq!(read_user_version(&db).unwrap(), SCHEMA_VERSION + 1);
    }

    #[tokio::test]
    async fn offline_in_a_bare_environment_has_no_fail_and_prints_one_line_per_check() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            home: Some(dir.path().join("home")),
            data_dir: Some(dir.path().join("data")),
            runtime_dir: None,
            pair_file: Some(dir.path().join("pair")),
        };
        let probe = Fake(ExtensionState::BusUnreachable("no bus".into()));
        let checks = run_checks(
            &probe,
            &FakeKeystore(Err("x".into())),
            &paths,
            true,
            "1.0.0",
        )
        .await;
        assert!(
            checks.iter().all(|c| c.status != Status::Fail),
            "{checks:?}"
        );
        let text = render(&checks);
        assert_eq!(text.lines().count(), 6, "{text}");
        for line in text.lines() {
            let (word, rest) = line.split_once(' ').unwrap();
            assert!(["ok", "warn", "fail"].contains(&word), "{line}");
            assert!(rest.contains(": "), "{line}");
        }
        assert!(text.contains("warn extension:"), "{text}");
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    struct Gone;
    impl ExtensionProbe for Gone {
        async fn probe(&self) -> ExtensionState {
            ExtensionState::Absent
        }
    }
    struct Down;
    impl KeystoreProbe for Down {
        async fn check(&self) -> Result<(), String> {
            Err("down".into())
        }
    }

    /// The probe's mapping of a missing default keyring, behind the trait.
    struct NoDefaultKeyring;
    impl KeystoreProbe for NoDefaultKeyring {
        async fn check(&self) -> Result<(), String> {
            worklens_platform_linux_gnome::keystore_probe_outcome(None).map_err(|e| e.to_string())
        }
    }

    #[tokio::test]
    async fn a_missing_default_keyring_fails_online_and_skips_offline() {
        let online = check_keystore(&NoDefaultKeyring, false).await;
        assert_eq!(online.status, Status::Fail, "{online:?}");
        assert!(online.detail.contains("no default keyring"), "{online:?}");
        let offline = check_keystore(&NoDefaultKeyring, true).await;
        assert_eq!(offline.status, Status::Ok);
    }

    #[tokio::test]
    async fn without_home_everything_warns_and_nothing_fails_offline() {
        let paths = Paths {
            home: None,
            data_dir: None,
            runtime_dir: None,
            pair_file: None,
        };
        let checks = run_checks(&Gone, &Down, &paths, true, "1").await;
        assert!(
            checks.iter().all(|c| c.status != Status::Fail),
            "{checks:?}"
        );
        assert_eq!(checks.len(), 6);
    }

    #[test]
    fn bundle_settings_read_the_database_without_touching_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("worklens.db");
        let store = worklens_core::store::Store::open(&db).unwrap();
        let saved = AppSettings {
            never_include: vec!["secret client".into()],
            ..AppSettings::default()
        };
        settings::save(&store, &saved).unwrap();
        drop(store);
        let names = |d: &Path| {
            let mut v: Vec<_> = std::fs::read_dir(d)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            v.sort();
            v
        };
        let before = names(dir.path());
        let got = bundle_settings(Some(&db)).unwrap();
        assert_eq!(got.never_include, saved.never_include);
        assert_eq!(
            names(dir.path()),
            before,
            "-wal/-shm or other files appeared"
        );
        assert!(bundle_settings(Some(&dir.path().join("missing.db"))).is_err());
        assert!(bundle_settings(None).is_err());
    }
}
