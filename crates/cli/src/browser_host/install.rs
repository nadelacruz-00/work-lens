//! `worklens browser-helper install|status|uninstall`: the native-messaging
//! host installer (spec T9). Unix only (see `main.rs`).

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};

use crate::import_v1::Failure;

/// Host manifest name the extension passes to `connectNative`.
pub const HOST_NAME: &str = "com.nadelacruz.worklens";
/// The Chromium extension id, embedded at build time.
pub const EXTENSION_ID: &str = include_str!("../../../../extensions/browser/EXTENSION_ID");
/// The Firefox-family extension id (`browser_specific_settings.gecko.id`).
pub const GECKO_ID: &str = "worklens@nadelacruz-00.github.io";

#[derive(Debug, Args)]
pub struct BrowserHelper {
    #[command(subcommand)]
    action: Action,
    /// Treat this directory as the home directory (tests, packaging).
    #[arg(long, global = true)]
    home: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Copy the host to ~/Library/Application Support/WorkLens/bin and write a manifest per detected browser.
    Install {
        /// Overwrite a host binary or wrapper WorkLens did not write.
        #[arg(long)]
        force: bool,
    },
    /// Print `installed | missing | outdated (host <v> != app <v>)` per browser.
    Status {
        /// One JSON object with stable field names (for the app).
        #[arg(long)]
        json: bool,
    },
    /// Remove only the files `install` wrote.
    Uninstall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Chromium,
    Gecko,
}

#[derive(Debug, Clone, Copy)]
pub struct Browser {
    pub family: &'static str,
    pub kind: Kind,
    /// Detected when this directory (relative to home) exists.
    pub config_dir: &'static str,
    /// Where the manifest goes (relative to home).
    pub manifest_dir: &'static str,
}

pub const BROWSERS: &[Browser] = &[
    Browser {
        family: "chromium",
        kind: Kind::Chromium,
        config_dir: "Library/Application Support/Chromium",
        manifest_dir: "Library/Application Support/Chromium/NativeMessagingHosts",
    },
    Browser {
        family: "brave",
        kind: Kind::Chromium,
        config_dir: "Library/Application Support/BraveSoftware/Brave-Browser",
        manifest_dir: "Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts",
    },
    // Only where installed: never create ~/Library/Application Support/Google/Chrome.
    Browser {
        family: "chrome",
        kind: Kind::Chromium,
        config_dir: "Library/Application Support/Google/Chrome",
        manifest_dir: "Library/Application Support/Google/Chrome/NativeMessagingHosts",
    },
    Browser {
        family: "firefox",
        kind: Kind::Gecko,
        config_dir: "Library/Application Support/Firefox",
        manifest_dir: "Library/Application Support/Mozilla/NativeMessagingHosts",
    },
    // Zen's path is the one other tools document (1Password's manifest goes
    // in ~/Library/Application Support/zen/NativeMessagingHosts); Zen's own docs do not state it.
    Browser {
        family: "zen",
        kind: Kind::Gecko,
        config_dir: "Library/Application Support/zen",
        manifest_dir: "Library/Application Support/zen/NativeMessagingHosts",
    },
];

/// The stable host: a copy of the running binary.
const HOST_BINARY: &str = "worklens-browser-host";
const BIN_DIR: &str = "Library/Application Support/WorkLens/bin";

/// One browser's state for `status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLine {
    pub family: &'static str,
    /// For people: `installed`, `missing`, `outdated (...)`.
    pub state: String,
    /// For `status --json`: `installed`, `missing` or `outdated`.
    pub code: &'static str,
    /// For `status --json`, when outdated: `hostVersion` (the installed host
    /// is another version than the app) or `manifest` (the manifest differs
    /// from what install writes).
    pub reason: Option<&'static str>,
}

fn bin_dir(home: &Path) -> PathBuf {
    home.join(BIN_DIR)
}

fn host_binary(home: &Path) -> PathBuf {
    bin_dir(home).join(HOST_BINARY)
}

/// Records the sha256 of the copy `install` wrote, so `uninstall` removes
/// only that exact file.
fn owner_marker(home: &Path) -> PathBuf {
    bin_dir(home).join(".worklens-browser-host.owner")
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn wrapper_path(home: &Path, b: &Browser) -> PathBuf {
    bin_dir(home).join(format!("{HOST_BINARY}-{}", b.family))
}

fn manifest_path(home: &Path, b: &Browser) -> PathBuf {
    home.join(b.manifest_dir).join(format!("{HOST_NAME}.json"))
}

fn detected(home: &Path) -> impl Iterator<Item = &'static Browser> + '_ {
    BROWSERS.iter().filter(|b| home.join(b.config_dir).is_dir())
}

/// Shell text for a double-quoted path.
fn dq(path: &Path) -> String {
    let mut out = String::new();
    for c in path.to_string_lossy().chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn wrapper_text(home: &Path, b: &Browser) -> String {
    format!(
        "#!/bin/sh\nexec \"{}\" browser-host --browser {} \"$@\"\n",
        dq(&host_binary(home)),
        b.family
    )
}

fn is_our_wrapper(text: &str) -> bool {
    text.starts_with("#!/bin/sh\nexec \"") && text.contains("browser-host --browser ")
}

/// The manifest as JSON; fails when the wrapper path is not valid UTF-8.
fn manifest_value(home: &Path, b: &Browser) -> Result<serde_json::Value, String> {
    let path = serde_json::to_value(wrapper_path(home, b))
        .map_err(|_| format!("{} is not valid UTF-8; pass --home <dir>", home.display()))?;
    let mut m = serde_json::json!({
        "name": HOST_NAME,
        "description": "WorkLens browser helper",
        "path": path,
        "type": "stdio",
    });
    match b.kind {
        Kind::Chromium => {
            m["allowed_origins"] =
                serde_json::json!([format!("chrome-extension://{}/", EXTENSION_ID.trim())]);
        }
        Kind::Gecko => m["allowed_extensions"] = serde_json::json!([GECKO_ID]),
    }
    Ok(m)
}

fn manifest_text(home: &Path, b: &Browser) -> Result<String, String> {
    let mut text = serde_json::to_string_pretty(&manifest_value(home, b)?)
        .map_err(|e| format!("cannot serialise the manifest: {e}"))?;
    text.push('\n');
    Ok(text)
}

/// Writes `bytes` to `path` through a temp file and a rename, so a reader
/// never sees half a file (and a running binary can be replaced).
fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let dir = path.parent().expect("paths here have a parent");
    fs::create_dir_all(dir)?;
    let name = path.file_name().expect("paths here have a name");
    let tmp = dir.join(format!(
        ".{}.tmp{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    let result = (|| {
        fs::write(&tmp, bytes)?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Copies the running binary to the stable path (a no-op when `source` is
/// already that file).
pub fn install(home: &Path, source: &Path, force: bool) -> Result<Vec<&'static str>, String> {
    let browsers: Vec<_> = detected(home).collect();
    if browsers.is_empty() {
        return Ok(vec![]);
    }
    let err = |what: &str, p: &Path, e: io::Error| format!("{what} {}: {e}", p.display());
    if home.to_str().is_none() {
        return Err(format!(
            "{} is not valid UTF-8; pass --home <dir>",
            home.display()
        ));
    }
    let dest = host_binary(home);
    let same = fs::canonicalize(source)
        .ok()
        .is_some_and(|s| fs::canonicalize(&dest).ok() == Some(s));
    if !force {
        // Check every target before writing any.
        if !same && dest.exists() && !owner_marker(home).exists() {
            return Err(format!(
                "{} exists and was not installed by WorkLens; pass --force to overwrite it",
                dest.display()
            ));
        }
        for b in &browsers {
            let w = wrapper_path(home, b);
            if w.exists() && !fs::read_to_string(&w).is_ok_and(|t| is_our_wrapper(&t)) {
                return Err(format!(
                    "{} exists and is not a WorkLens wrapper; pass --force to overwrite it",
                    w.display()
                ));
            }
        }
    }
    if !same {
        let bytes = fs::read(source).map_err(|e| err("cannot read", source, e))?;
        write_atomic(&dest, &bytes, 0o755).map_err(|e| err("cannot write", &dest, e))?;
        let marker = owner_marker(home);
        write_atomic(&marker, sha256_hex(&bytes).as_bytes(), 0o644)
            .map_err(|e| err("cannot write", &marker, e))?;
    }
    for b in &browsers {
        let w = wrapper_path(home, b);
        write_atomic(&w, wrapper_text(home, b).as_bytes(), 0o755)
            .map_err(|e| err("cannot write", &w, e))?;
        let m = manifest_path(home, b);
        write_atomic(&m, manifest_text(home, b)?.as_bytes(), 0o644)
            .map_err(|e| err("cannot write", &m, e))?;
    }
    Ok(browsers.iter().map(|b| b.family).collect())
}

/// How long the stable copy gets to answer `--version`.
pub const HOST_VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// What the stable copy said to `--version`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostVersion {
    /// It printed `worklens <v>`.
    Reported(String),
    /// Absent, not runnable, or it failed.
    Unknown,
    /// It did not exit within the timeout and was killed.
    TimedOut,
}

impl HostVersion {
    fn version(&self) -> Option<&str> {
        match self {
            Self::Reported(v) => Some(v),
            _ => None,
        }
    }
}

/// The version the stable copy reports (`worklens <v>`), if it exits
/// within `timeout`; a host that hangs is killed.
pub fn host_version_within(home: &Path, timeout: Duration) -> HostVersion {
    let Ok(mut child) = Command::new(host_binary(home))
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return HostVersion::Unknown;
    };
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return HostVersion::TimedOut;
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return HostVersion::Unknown;
            }
        }
    };
    if !status.success() {
        return HostVersion::Unknown;
    }
    let mut text = String::new();
    if let Some(mut out) = child.stdout.take() {
        use std::io::Read;
        let _ = out.read_to_string(&mut text);
    }
    text.split_whitespace()
        .last()
        .map_or(HostVersion::Unknown, |v| {
            HostVersion::Reported(v.to_owned())
        })
}

fn host_version(home: &Path) -> Option<String> {
    host_version_within(home, HOST_VERSION_TIMEOUT)
        .version()
        .map(str::to_owned)
}

/// A line per detected browser, and per browser that still has our manifest.
pub fn status(home: &Path, app_version: &str) -> Vec<StatusLine> {
    status_lines(home, app_version, host_version(home).as_deref())
}

/// [`status`] with the host's `--version` answer (to tell a hung host
/// apart), waiting at most `timeout` for it. The doctor calls it.
pub fn status_within(
    home: &Path,
    app_version: &str,
    timeout: Duration,
) -> (Vec<StatusLine>, HostVersion) {
    let host = host_version_within(home, timeout);
    (status_lines(home, app_version, host.version()), host)
}

/// `status --json` (S6's Privacy view reads it): one object with stable
/// field names, `{"appVersion", "hostVersion" (null when no runnable host
/// is installed), "browsers": [{"family", "state", "reason"?}]}`, `state`
/// one of `installed`, `missing`, `outdated`, and `reason` (outdated only)
/// `hostVersion` or `manifest`.
pub fn status_json(home: &Path, app_version: &str) -> serde_json::Value {
    let host = host_version(home);
    let browsers: Vec<serde_json::Value> = status_lines(home, app_version, host.as_deref())
        .into_iter()
        .map(|l| {
            let mut b = serde_json::json!({ "family": l.family, "state": l.code });
            if let Some(reason) = l.reason {
                b["reason"] = reason.into();
            }
            b
        })
        .collect();
    serde_json::json!({
        "appVersion": app_version,
        "hostVersion": host,
        "browsers": browsers,
    })
}

fn status_lines(home: &Path, app_version: &str, host: Option<&str>) -> Vec<StatusLine> {
    BROWSERS
        .iter()
        .filter(|b| home.join(b.config_dir).is_dir() || manifest_path(home, b).exists())
        .map(|b| {
            let on_disk = fs::read_to_string(manifest_path(home, b)).ok();
            let present = on_disk.is_some() && wrapper_path(home, b).is_file();
            let current = on_disk
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .is_some_and(|v| manifest_value(home, b).is_ok_and(|want| v == want));
            let (state, code, reason) = match (host, present) {
                (Some(h), true) if h != app_version => (
                    format!("outdated (host {h} != app {app_version})"),
                    "outdated",
                    Some("hostVersion"),
                ),
                (Some(_), true) if !current => (
                    "outdated (manifest differs)".to_owned(),
                    "outdated",
                    Some("manifest"),
                ),
                (Some(_), true) => ("installed".to_owned(), "installed", None),
                _ => ("missing".to_owned(), "missing", None),
            };
            StatusLine {
                family: b.family,
                state,
                code,
                reason,
            }
        })
        .collect()
}

/// What `uninstall` did.
#[derive(Debug, Default)]
pub struct Uninstalled {
    pub removed: Vec<PathBuf>,
    /// Files left in place, each with the reason.
    pub kept: Vec<String>,
}

/// Removes our manifests (name matches), our wrappers (content matches) and
/// the stable copy; returns what was removed.
pub fn uninstall(home: &Path) -> Result<Uninstalled, String> {
    let mut removed = Vec::new();
    let mut remove = |p: PathBuf| -> Result<(), String> {
        match fs::remove_file(&p) {
            Ok(()) => {
                removed.push(p);
                Ok(())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("cannot remove {}: {e}", p.display())),
        }
    };
    for b in BROWSERS {
        let m = manifest_path(home, b);
        let ours = fs::read_to_string(&m)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .is_some_and(|v| {
                v["name"] == HOST_NAME
                    && manifest_value(home, b).is_ok_and(|want| v["path"] == want["path"])
            });
        if ours {
            remove(m)?;
        }
        let w = wrapper_path(home, b);
        if fs::read_to_string(&w).is_ok_and(|t| is_our_wrapper(&t)) {
            remove(w)?;
        }
    }
    let host = host_binary(home);
    let marker = owner_marker(home);
    let mut kept = Vec::new();
    if host.exists() {
        let recorded = fs::read_to_string(&marker).ok();
        let actual = fs::read(&host).ok().map(|b| sha256_hex(&b));
        match (recorded, actual) {
            (None, _) => kept.push(format!(
                "{}: not installed by WorkLens (no ownership marker)",
                host.display()
            )),
            (Some(r), Some(a)) if r.trim() == a => {
                remove(host)?;
                remove(marker)?;
            }
            _ => kept.push(format!(
                "{}: changed since install (does not match the recorded checksum)",
                host.display()
            )),
        }
    } else {
        remove(marker)?;
    }
    Ok(Uninstalled { removed, kept })
}

fn home_dir(arg: Option<PathBuf>) -> Result<PathBuf, Failure> {
    let home = arg
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(PathBuf::from)
        })
        .ok_or_else(|| Failure {
            code: 2,
            message: "HOME is not set; pass --home <dir>".into(),
        })?;
    // Manifest paths must be absolute.
    std::path::absolute(&home).map_err(|e| Failure {
        code: 2,
        message: format!("cannot resolve {}: {e}", home.display()),
    })
}

pub fn run(args: BrowserHelper) -> Result<(), Failure> {
    let home = home_dir(args.home)?;
    let fail = |message: String| Failure { code: 1, message };
    match args.action {
        Action::Install { force } => {
            let source = std::env::current_exe()
                .map_err(|e| fail(format!("cannot find the running binary: {e}")))?;
            let done = install(&home, &source, force).map_err(fail)?;
            if done.is_empty() {
                println!("no supported browser found under {}", home.display());
            }
            for family in done {
                println!("{family}: installed");
            }
        }
        Action::Status { json: true } => {
            println!("{}", status_json(&home, env!("CARGO_PKG_VERSION")));
        }
        Action::Status { json: false } => {
            for line in status(&home, env!("CARGO_PKG_VERSION")) {
                println!("{}: {}", line.family, line.state);
            }
        }
        Action::Uninstall => {
            let done = uninstall(&home).map_err(fail)?;
            for p in done.removed {
                println!("removed {}", p.display());
            }
            for why in done.kept {
                println!("kept {why}");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(dirs: &[&str]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        for d in dirs {
            fs::create_dir_all(home.path().join(d)).unwrap();
        }
        home
    }

    /// A stand-in for the `worklens` binary whose `--version` prints `v`.
    fn stub(dir: &Path, version: &str) -> PathBuf {
        let p = dir.join(format!("stub-{version}"));
        fs::write(&p, format!("#!/bin/sh\necho \"worklens {version}\"\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn manifest(home: &Path, dir: &str) -> PathBuf {
        home.join(dir).join(format!("{HOST_NAME}.json"))
    }

    #[test]
    fn only_present_browsers_get_manifests() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/Firefox",
        ]);
        let src = stub(home.path(), "1.0.0");
        let done = install(home.path(), &src, false).unwrap();
        assert_eq!(done, vec!["chromium", "firefox"]);
        assert!(
            manifest(
                home.path(),
                "Library/Application Support/Chromium/NativeMessagingHosts"
            )
            .exists()
        );
        assert!(
            manifest(
                home.path(),
                "Library/Application Support/Mozilla/NativeMessagingHosts"
            )
            .exists()
        );
        assert!(
            !home
                .path()
                .join("Library/Application Support/Google/Chrome")
                .exists()
        );
        assert!(
            !home
                .path()
                .join("Library/Application Support/BraveSoftware")
                .exists()
        );
        assert!(!home.path().join("Library/Application Support/zen").exists());
    }

    #[test]
    fn every_supported_browser_has_its_documented_dir() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/BraveSoftware/Brave-Browser",
            "Library/Application Support/Google/Chrome",
            "Library/Application Support/Firefox",
            "Library/Application Support/zen",
        ]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src, false).unwrap();
        for d in [
            "Library/Application Support/Chromium/NativeMessagingHosts",
            "Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts",
            "Library/Application Support/Google/Chrome/NativeMessagingHosts",
            "Library/Application Support/Mozilla/NativeMessagingHosts",
            "Library/Application Support/zen/NativeMessagingHosts",
        ] {
            assert!(manifest(home.path(), d).exists(), "{d}");
        }
    }

    #[test]
    fn manifests_are_exact() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/Firefox",
        ]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src, false).unwrap();
        let bin = home.path().join("Library/Application Support/WorkLens/bin");
        let read = |p: PathBuf| -> serde_json::Value {
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o644
            );
            serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
        };
        let chromium = read(manifest(
            home.path(),
            "Library/Application Support/Chromium/NativeMessagingHosts",
        ));
        assert_eq!(
            chromium,
            serde_json::json!({
                "name": "com.nadelacruz.worklens",
                "description": "WorkLens browser helper",
                "path": bin.join("worklens-browser-host-chromium"),
                "type": "stdio",
                "allowed_origins": ["chrome-extension://hnhcocffihjhpjbbimhpfipdafcbaebe/"],
            })
        );
        let firefox = read(manifest(
            home.path(),
            "Library/Application Support/Mozilla/NativeMessagingHosts",
        ));
        assert_eq!(
            firefox,
            serde_json::json!({
                "name": "com.nadelacruz.worklens",
                "description": "WorkLens browser helper",
                "path": bin.join("worklens-browser-host-firefox"),
                "type": "stdio",
                "allowed_extensions": ["worklens@nadelacruz-00.github.io"],
            })
        );
    }

    #[test]
    fn extension_id_matches_the_file() {
        let file = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../extensions/browser/EXTENSION_ID"
        ))
        .unwrap();
        assert_eq!(EXTENSION_ID.trim(), file.trim());
        assert_eq!(EXTENSION_ID.trim().len(), 32);
    }

    /// The extension's copies of the host name and the Firefox-family id.
    #[test]
    fn host_name_and_gecko_id_match_the_extension() {
        let protocol: serde_json::Value =
            serde_json::from_str(include_str!("../../../../extensions/browser/protocol.json"))
                .unwrap();
        assert_eq!(protocol["hostName"], HOST_NAME);
        let firefox: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../extensions/browser/manifest.firefox.json"
        ))
        .unwrap();
        assert_eq!(
            firefox["browser_specific_settings"]["gecko"]["id"],
            GECKO_ID
        );
    }

    #[test]
    fn status_json_has_stable_fields_for_every_state() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/Firefox",
        ]);
        assert_eq!(
            status_json(home.path(), "1.0.0"),
            serde_json::json!({
                "appVersion": "1.0.0",
                "hostVersion": null,
                "browsers": [
                    {"family": "chromium", "state": "missing"},
                    {"family": "firefox", "state": "missing"},
                ]
            })
        );
        install(home.path(), &stub(home.path(), "1.0.0"), false).unwrap();
        assert_eq!(
            status_json(home.path(), "1.0.0")["browsers"],
            serde_json::json!([
                {"family": "chromium", "state": "installed"},
                {"family": "firefox", "state": "installed"},
            ])
        );
        let old = status_json(home.path(), "2.0.0");
        assert_eq!(old["hostVersion"], "1.0.0");
        assert_eq!(
            old["browsers"][0],
            serde_json::json!({"family": "chromium", "state": "outdated", "reason": "hostVersion"})
        );
        let f = manifest(
            home.path(),
            "Library/Application Support/Mozilla/NativeMessagingHosts",
        );
        let text = fs::read_to_string(&f).unwrap();
        fs::write(&f, text.replace(GECKO_ID, "someone@else")).unwrap();
        assert_eq!(
            status_json(home.path(), "1.0.0")["browsers"][1],
            serde_json::json!({"family": "firefox", "state": "outdated", "reason": "manifest"})
        );
    }

    #[test]
    fn stable_copy_and_wrappers_are_executable() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/zen",
        ]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src, false).unwrap();
        let bin = home.path().join("Library/Application Support/WorkLens/bin");
        let copy = bin.join("worklens-browser-host");
        assert_eq!(fs::read(&copy).unwrap(), fs::read(&src).unwrap());
        assert_eq!(
            fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
            0o755
        );
        let wrapper = bin.join("worklens-browser-host-zen");
        assert_eq!(
            fs::metadata(&wrapper).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            fs::read_to_string(&wrapper).unwrap(),
            format!(
                "#!/bin/sh\nexec \"{}\" browser-host --browser zen \"$@\"\n",
                copy.display()
            )
        );
        assert!(bin.join("worklens-browser-host-chromium").exists());
        assert!(!bin.join("worklens-browser-host-firefox").exists());
    }

    #[test]
    fn install_is_idempotent_and_leaves_no_temp_files() {
        let home = temp_home(&["Library/Application Support/Firefox"]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src, false).unwrap();
        install(home.path(), &src, false).unwrap();
        let names: Vec<_> =
            fs::read_dir(home.path().join("Library/Application Support/WorkLens/bin"))
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
        assert_eq!(names.len(), 3, "{names:?}");
    }

    #[test]
    fn manifests_point_under_home_local_bin() {
        // The stable path is always under the HOME bin dir, whatever the source.
        let home = temp_home(&["Library/Application Support/Firefox"]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src, false).unwrap();
        let m = fs::read_to_string(manifest(
            home.path(),
            "Library/Application Support/Mozilla/NativeMessagingHosts",
        ))
        .unwrap();
        assert!(!m.contains(".mount_"));
        assert!(
            m.contains(
                &home
                    .path()
                    .join("Library/Application Support/WorkLens/bin")
                    .display()
                    .to_string()
            )
        );
    }

    #[test]
    fn status_installed_missing_outdated() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/Firefox",
        ]);
        let before = status(home.path(), "1.0.0");
        assert!(before.iter().all(|l| l.state == "missing"), "{before:?}");
        assert_eq!(before.len(), 2);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src, false).unwrap();
        let ok = status(home.path(), "1.0.0");
        assert!(ok.iter().all(|l| l.state == "installed"), "{ok:?}");
        let old = status(home.path(), "2.0.0");
        assert!(
            old.iter()
                .all(|l| l.state == "outdated (host 1.0.0 != app 2.0.0)"),
            "{old:?}"
        );
        // A removed wrapper is missing for that browser only.
        fs::remove_file(
            home.path()
                .join("Library/Application Support/WorkLens/bin/worklens-browser-host-firefox"),
        )
        .unwrap();
        let s = status(home.path(), "1.0.0");
        assert_eq!(
            s.iter().find(|l| l.family == "firefox").unwrap().state,
            "missing"
        );
        assert_eq!(
            s.iter().find(|l| l.family == "chromium").unwrap().state,
            "installed"
        );
    }

    #[test]
    fn uninstall_removes_only_our_files() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/Firefox",
        ]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src, false).unwrap();
        let other_m = home
            .path()
            .join("Library/Application Support/Mozilla/NativeMessagingHosts/other.json");
        fs::write(&other_m, "{}").unwrap();
        let other_b = home
            .path()
            .join("Library/Application Support/WorkLens/bin/mytool");
        fs::write(&other_b, "x").unwrap();
        let removed = uninstall(home.path()).unwrap().removed;
        assert_eq!(removed.len(), 2 + 2 + 1 + 1);
        assert!(other_m.exists() && other_b.exists());
        assert!(
            !manifest(
                home.path(),
                "Library/Application Support/Mozilla/NativeMessagingHosts"
            )
            .exists()
        );
        assert!(
            !home
                .path()
                .join("Library/Application Support/WorkLens/bin/worklens-browser-host")
                .exists()
        );
        assert!(
            !home
                .path()
                .join("Library/Application Support/WorkLens/bin/worklens-browser-host-chromium")
                .exists()
        );
        assert!(
            home.path()
                .join("Library/Application Support/Chromium")
                .exists()
        );
        // Idempotent.
        assert!(uninstall(home.path()).unwrap().removed.is_empty());
    }

    #[test]
    fn uninstall_leaves_a_foreign_manifest_and_wrapper_alone() {
        let home = temp_home(&["Library/Application Support/Firefox"]);
        let m = manifest(
            home.path(),
            "Library/Application Support/Mozilla/NativeMessagingHosts",
        );
        fs::create_dir_all(m.parent().unwrap()).unwrap();
        fs::write(&m, r#"{"name":"someone.else"}"#).unwrap();
        let w = home
            .path()
            .join("Library/Application Support/WorkLens/bin/worklens-browser-host-firefox");
        fs::create_dir_all(w.parent().unwrap()).unwrap();
        fs::write(&w, "#!/bin/sh\necho mine\n").unwrap();
        assert!(uninstall(home.path()).unwrap().removed.is_empty());
        assert!(m.exists() && w.exists());
    }

    fn bin(home: &Path) -> PathBuf {
        home.join("Library/Application Support/WorkLens/bin")
    }

    #[test]
    fn a_foreign_host_binary_survives_uninstall() {
        let home = temp_home(&[]);
        let foreign = bin(home.path()).join("worklens-browser-host");
        fs::create_dir_all(foreign.parent().unwrap()).unwrap();
        fs::write(&foreign, "mine").unwrap();
        let done = uninstall(home.path()).unwrap();
        assert!(foreign.exists() && done.removed.is_empty());
        assert_eq!(done.kept.len(), 1, "{:?}", done.kept);
        assert!(
            done.kept[0].contains("not installed by WorkLens"),
            "{:?}",
            done.kept
        );
    }

    #[test]
    fn an_installed_host_binary_and_its_marker_are_removed() {
        let home = temp_home(&["Library/Application Support/Firefox"]);
        install(home.path(), &stub(home.path(), "1.0.0"), false).unwrap();
        let marker = bin(home.path()).join(".worklens-browser-host.owner");
        assert_eq!(fs::read_to_string(&marker).unwrap().trim().len(), 64);
        let done = uninstall(home.path()).unwrap();
        assert!(done.kept.is_empty());
        assert!(!marker.exists());
        assert!(!bin(home.path()).join("worklens-browser-host").exists());
    }

    #[test]
    fn a_host_binary_modified_after_install_survives_with_a_reason() {
        let home = temp_home(&["Library/Application Support/Firefox"]);
        install(home.path(), &stub(home.path(), "1.0.0"), false).unwrap();
        let host = bin(home.path()).join("worklens-browser-host");
        fs::write(&host, "edited").unwrap();
        let done = uninstall(home.path()).unwrap();
        assert!(host.exists());
        assert!(
            done.kept[0].contains("changed since install"),
            "{:?}",
            done.kept
        );
    }

    #[test]
    fn a_relative_home_becomes_absolute() {
        let h = home_dir(Some(PathBuf::from("rel/home"))).unwrap();
        assert!(h.is_absolute(), "{h:?}");
        assert!(h.ends_with("rel/home"));
    }

    // Linux-only: APFS on macOS refuses to create a directory whose name is not
    // valid UTF-8 ("Illegal byte sequence"), so the setup itself fails there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_non_utf8_home_is_an_error_not_a_panic() {
        use std::os::unix::ffi::OsStrExt;
        let root = temp_home(&[]);
        let home = root.path().join(std::ffi::OsStr::from_bytes(b"h\xff"));
        fs::create_dir_all(home.join("Library/Application Support/Firefox")).unwrap();
        let src = stub(root.path(), "1.0.0");
        assert!(install(&home, &src, false).is_err());
    }

    #[test]
    fn wrapper_quoting_survives_spaces_quotes_and_dollars() {
        let root = temp_home(&[]);
        let home = root.path().join("a b\"c$d`e");
        fs::create_dir_all(home.join("Library/Application Support/Firefox")).unwrap();
        let src = root.path().join("echo-stub");
        fs::write(&src, "#!/bin/sh\necho \"$@\"\n").unwrap();
        fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).unwrap();
        install(&home, &src, false).unwrap();
        let out = std::process::Command::new(bin(&home).join("worklens-browser-host-firefox"))
            .args(["m.json", "x y"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "browser-host --browser firefox m.json x y\n"
        );
    }

    #[test]
    fn uninstall_keeps_a_manifest_not_pointing_at_our_wrapper() {
        let home = temp_home(&["Library/Application Support/Firefox"]);
        let m = manifest(
            home.path(),
            "Library/Application Support/Mozilla/NativeMessagingHosts",
        );
        fs::create_dir_all(m.parent().unwrap()).unwrap();
        fs::write(
            &m,
            format!(r#"{{"name":"{HOST_NAME}","path":"/usr/bin/other"}}"#),
        )
        .unwrap();
        uninstall(home.path()).unwrap();
        assert!(m.exists());
    }

    #[test]
    fn status_is_outdated_when_a_manifest_differs_from_what_install_writes() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/Firefox",
        ]);
        install(home.path(), &stub(home.path(), "1.0.0"), false).unwrap();
        let m = manifest(
            home.path(),
            "Library/Application Support/Chromium/NativeMessagingHosts",
        );
        let text = fs::read_to_string(&m).unwrap();
        fs::write(&m, text.replace("hnhcocffihjhpjbbimhpfipdafcbaebe", "aaaa")).unwrap();
        let f = manifest(
            home.path(),
            "Library/Application Support/Mozilla/NativeMessagingHosts",
        );
        let text = fs::read_to_string(&f).unwrap();
        fs::write(
            &f,
            text.replace("worklens-browser-host-firefox", "elsewhere"),
        )
        .unwrap();
        let s = status(home.path(), "1.0.0");
        for l in &s {
            assert!(l.state.starts_with("outdated (manifest differs"), "{s:?}");
        }
    }

    #[test]
    fn install_refuses_a_foreign_host_binary_and_writes_nothing() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/Firefox",
        ]);
        let foreign = bin(home.path()).join("worklens-browser-host");
        fs::create_dir_all(foreign.parent().unwrap()).unwrap();
        fs::write(&foreign, "mine").unwrap();
        let e = install(home.path(), &stub(home.path(), "1.0.0"), false).unwrap_err();
        assert!(
            e.contains("worklens-browser-host") && e.contains("--force"),
            "{e}"
        );
        assert_eq!(fs::read_to_string(&foreign).unwrap(), "mine");
        assert_eq!(fs::read_dir(bin(home.path())).unwrap().count(), 1);
        assert!(
            !manifest(
                home.path(),
                "Library/Application Support/Mozilla/NativeMessagingHosts"
            )
            .exists()
        );
    }

    #[test]
    fn install_refuses_a_foreign_wrapper_and_writes_nothing() {
        let home = temp_home(&[
            "Library/Application Support/Chromium",
            "Library/Application Support/Firefox",
        ]);
        let w = bin(home.path()).join("worklens-browser-host-firefox");
        fs::create_dir_all(w.parent().unwrap()).unwrap();
        fs::write(&w, "#!/bin/sh\necho mine\n").unwrap();
        let e = install(home.path(), &stub(home.path(), "1.0.0"), false).unwrap_err();
        assert!(
            e.contains("worklens-browser-host-firefox") && e.contains("--force"),
            "{e}"
        );
        assert_eq!(fs::read_to_string(&w).unwrap(), "#!/bin/sh\necho mine\n");
        assert!(!bin(home.path()).join("worklens-browser-host").exists());
        assert!(
            !manifest(
                home.path(),
                "Library/Application Support/Chromium/NativeMessagingHosts"
            )
            .exists()
        );
    }

    #[test]
    fn force_overwrites_a_foreign_binary_and_wrapper() {
        let home = temp_home(&["Library/Application Support/Firefox"]);
        let host = bin(home.path()).join("worklens-browser-host");
        let w = bin(home.path()).join("worklens-browser-host-firefox");
        fs::create_dir_all(host.parent().unwrap()).unwrap();
        fs::write(&host, "mine").unwrap();
        fs::write(&w, "mine").unwrap();
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src, true).unwrap();
        assert_eq!(fs::read(&host).unwrap(), fs::read(&src).unwrap());
        assert!(is_our_wrapper(&fs::read_to_string(&w).unwrap()));
        // And the files are now ours: uninstall removes them.
        assert!(uninstall(home.path()).unwrap().kept.is_empty());
    }

    #[test]
    fn reinstall_over_our_own_files_succeeds_even_after_an_upgrade() {
        let home = temp_home(&["Library/Application Support/Firefox"]);
        install(home.path(), &stub(home.path(), "1.0.0"), false).unwrap();
        install(home.path(), &stub(home.path(), "2.0.0"), false).unwrap();
        // A present marker is ours even when the binary was since replaced.
        fs::write(bin(home.path()).join("worklens-browser-host"), "older").unwrap();
        install(home.path(), &stub(home.path(), "3.0.0"), false).unwrap();
        assert_eq!(status(home.path(), "3.0.0")[0].state, "installed");
    }
}
