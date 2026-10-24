//! `worklens browser-helper install|status|uninstall`: the native-messaging
//! host installer (spec T9). Unix only (see `main.rs`).

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    /// Copy the host to ~/.local/bin and write a manifest per detected browser.
    Install,
    /// Print `installed | missing | outdated (host <v> != app <v>)` per browser.
    Status,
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
        config_dir: ".config/chromium",
        manifest_dir: ".config/chromium/NativeMessagingHosts",
    },
    Browser {
        family: "brave",
        kind: Kind::Chromium,
        config_dir: ".config/BraveSoftware/Brave-Browser",
        manifest_dir: ".config/BraveSoftware/Brave-Browser/NativeMessagingHosts",
    },
    // Only where installed: never create ~/.config/google-chrome.
    Browser {
        family: "chrome",
        kind: Kind::Chromium,
        config_dir: ".config/google-chrome",
        manifest_dir: ".config/google-chrome/NativeMessagingHosts",
    },
    Browser {
        family: "firefox",
        kind: Kind::Gecko,
        config_dir: ".mozilla",
        manifest_dir: ".mozilla/native-messaging-hosts",
    },
    // Zen's path is the one other tools document (1Password's manifest goes
    // in ~/.zen/native-messaging-hosts); Zen's own docs do not state it.
    Browser {
        family: "zen",
        kind: Kind::Gecko,
        config_dir: ".zen",
        manifest_dir: ".zen/native-messaging-hosts",
    },
];

/// The stable host: a copy of the running binary.
const HOST_BINARY: &str = "worklens-browser-host";
const BIN_DIR: &str = ".local/bin";

/// One browser's state for `status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLine {
    pub family: &'static str,
    pub state: String,
}

fn bin_dir(home: &Path) -> PathBuf {
    home.join(BIN_DIR)
}

fn host_binary(home: &Path) -> PathBuf {
    bin_dir(home).join(HOST_BINARY)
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

fn manifest_text(home: &Path, b: &Browser) -> String {
    let mut m = serde_json::json!({
        "name": HOST_NAME,
        "description": "WorkLens browser helper",
        "path": wrapper_path(home, b),
        "type": "stdio",
    });
    match b.kind {
        Kind::Chromium => {
            m["allowed_origins"] =
                serde_json::json!([format!("chrome-extension://{}/", EXTENSION_ID.trim())]);
        }
        Kind::Gecko => m["allowed_extensions"] = serde_json::json!([GECKO_ID]),
    }
    let mut text = serde_json::to_string_pretty(&m).expect("a JSON value serialises");
    text.push('\n');
    text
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
pub fn install(home: &Path, source: &Path) -> Result<Vec<&'static str>, String> {
    let browsers: Vec<_> = detected(home).collect();
    if browsers.is_empty() {
        return Ok(vec![]);
    }
    let err = |what: &str, p: &Path, e: io::Error| format!("{what} {}: {e}", p.display());
    let dest = host_binary(home);
    let same = fs::canonicalize(source)
        .ok()
        .is_some_and(|s| fs::canonicalize(&dest).ok() == Some(s));
    if !same {
        let bytes = fs::read(source).map_err(|e| err("cannot read", source, e))?;
        write_atomic(&dest, &bytes, 0o755).map_err(|e| err("cannot write", &dest, e))?;
    }
    for b in &browsers {
        let w = wrapper_path(home, b);
        write_atomic(&w, wrapper_text(home, b).as_bytes(), 0o755)
            .map_err(|e| err("cannot write", &w, e))?;
        let m = manifest_path(home, b);
        write_atomic(&m, manifest_text(home, b).as_bytes(), 0o644)
            .map_err(|e| err("cannot write", &m, e))?;
    }
    Ok(browsers.iter().map(|b| b.family).collect())
}

/// The version the stable copy reports (`worklens <v>`), if it runs.
fn host_version(home: &Path) -> Option<String> {
    let out = Command::new(host_binary(home))
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace().last().map(str::to_owned)
}

/// A line per detected browser, and per browser that still has our manifest.
pub fn status(home: &Path, app_version: &str) -> Vec<StatusLine> {
    let host = host_version(home);
    BROWSERS
        .iter()
        .filter(|b| home.join(b.config_dir).is_dir() || manifest_path(home, b).exists())
        .map(|b| {
            let present = manifest_path(home, b).is_file() && wrapper_path(home, b).is_file();
            let state = match (&host, present) {
                (Some(h), true) if h == app_version => "installed".to_owned(),
                (Some(h), true) => format!("outdated (host {h} != app {app_version})"),
                _ => "missing".to_owned(),
            };
            StatusLine {
                family: b.family,
                state,
            }
        })
        .collect()
}

/// Removes our manifests (name matches), our wrappers (content matches) and
/// the stable copy; returns what was removed.
pub fn uninstall(home: &Path) -> Result<Vec<PathBuf>, String> {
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
            .is_some_and(|v| v["name"] == HOST_NAME);
        if ours {
            remove(m)?;
        }
        let w = wrapper_path(home, b);
        if fs::read_to_string(&w).is_ok_and(|t| is_our_wrapper(&t)) {
            remove(w)?;
        }
    }
    remove(host_binary(home))?;
    Ok(removed)
}

fn home_dir(arg: Option<PathBuf>) -> Result<PathBuf, Failure> {
    arg.or_else(|| {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
    })
    .ok_or_else(|| Failure {
        code: 2,
        message: "HOME is not set; pass --home <dir>".into(),
    })
}

pub fn run(args: BrowserHelper) -> Result<(), Failure> {
    let home = home_dir(args.home)?;
    let fail = |message: String| Failure { code: 1, message };
    match args.action {
        Action::Install => {
            let source = std::env::current_exe()
                .map_err(|e| fail(format!("cannot find the running binary: {e}")))?;
            let done = install(&home, &source).map_err(fail)?;
            if done.is_empty() {
                println!("no supported browser found under {}", home.display());
            }
            for family in done {
                println!("{family}: installed");
            }
        }
        Action::Status => {
            for line in status(&home, env!("CARGO_PKG_VERSION")) {
                println!("{}: {}", line.family, line.state);
            }
        }
        Action::Uninstall => {
            for p in uninstall(&home).map_err(fail)? {
                println!("removed {}", p.display());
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
        let home = temp_home(&[".config/chromium", ".mozilla"]);
        let src = stub(home.path(), "1.0.0");
        let done = install(home.path(), &src).unwrap();
        assert_eq!(done, vec!["chromium", "firefox"]);
        assert!(manifest(home.path(), ".config/chromium/NativeMessagingHosts").exists());
        assert!(manifest(home.path(), ".mozilla/native-messaging-hosts").exists());
        assert!(!home.path().join(".config/google-chrome").exists());
        assert!(!home.path().join(".config/BraveSoftware").exists());
        assert!(!home.path().join(".zen").exists());
    }

    #[test]
    fn every_supported_browser_has_its_documented_dir() {
        let home = temp_home(&[
            ".config/chromium",
            ".config/BraveSoftware/Brave-Browser",
            ".config/google-chrome",
            ".mozilla",
            ".zen",
        ]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src).unwrap();
        for d in [
            ".config/chromium/NativeMessagingHosts",
            ".config/BraveSoftware/Brave-Browser/NativeMessagingHosts",
            ".config/google-chrome/NativeMessagingHosts",
            ".mozilla/native-messaging-hosts",
            ".zen/native-messaging-hosts",
        ] {
            assert!(manifest(home.path(), d).exists(), "{d}");
        }
    }

    #[test]
    fn manifests_are_exact() {
        let home = temp_home(&[".config/chromium", ".mozilla"]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src).unwrap();
        let bin = home.path().join(".local/bin");
        let read = |p: PathBuf| -> serde_json::Value {
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o644
            );
            serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
        };
        let chromium = read(manifest(
            home.path(),
            ".config/chromium/NativeMessagingHosts",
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
        let firefox = read(manifest(home.path(), ".mozilla/native-messaging-hosts"));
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

    #[test]
    fn stable_copy_and_wrappers_are_executable() {
        let home = temp_home(&[".config/chromium", ".zen"]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src).unwrap();
        let bin = home.path().join(".local/bin");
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
        let home = temp_home(&[".mozilla"]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src).unwrap();
        install(home.path(), &src).unwrap();
        let names: Vec<_> = fs::read_dir(home.path().join(".local/bin"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[test]
    fn manifests_point_under_home_local_bin() {
        // The stable path is always under HOME/.local/bin, whatever the source.
        let home = temp_home(&[".mozilla"]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src).unwrap();
        let m =
            fs::read_to_string(manifest(home.path(), ".mozilla/native-messaging-hosts")).unwrap();
        assert!(!m.contains(".mount_"));
        assert!(m.contains(&home.path().join(".local/bin").display().to_string()));
    }

    #[test]
    fn status_installed_missing_outdated() {
        let home = temp_home(&[".config/chromium", ".mozilla"]);
        let before = status(home.path(), "1.0.0");
        assert!(before.iter().all(|l| l.state == "missing"), "{before:?}");
        assert_eq!(before.len(), 2);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src).unwrap();
        let ok = status(home.path(), "1.0.0");
        assert!(ok.iter().all(|l| l.state == "installed"), "{ok:?}");
        let old = status(home.path(), "2.0.0");
        assert!(
            old.iter()
                .all(|l| l.state == "outdated (host 1.0.0 != app 2.0.0)"),
            "{old:?}"
        );
        // A removed wrapper is missing for that browser only.
        fs::remove_file(home.path().join(".local/bin/worklens-browser-host-firefox")).unwrap();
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
        let home = temp_home(&[".config/chromium", ".mozilla"]);
        let src = stub(home.path(), "1.0.0");
        install(home.path(), &src).unwrap();
        let other_m = home
            .path()
            .join(".mozilla/native-messaging-hosts/other.json");
        fs::write(&other_m, "{}").unwrap();
        let other_b = home.path().join(".local/bin/mytool");
        fs::write(&other_b, "x").unwrap();
        let removed = uninstall(home.path()).unwrap();
        assert_eq!(removed.len(), 2 + 2 + 1);
        assert!(other_m.exists() && other_b.exists());
        assert!(!manifest(home.path(), ".mozilla/native-messaging-hosts").exists());
        assert!(
            !home
                .path()
                .join(".local/bin/worklens-browser-host")
                .exists()
        );
        assert!(
            !home
                .path()
                .join(".local/bin/worklens-browser-host-chromium")
                .exists()
        );
        assert!(home.path().join(".config/chromium").exists());
        // Idempotent.
        assert!(uninstall(home.path()).unwrap().is_empty());
    }

    #[test]
    fn uninstall_leaves_a_foreign_manifest_and_wrapper_alone() {
        let home = temp_home(&[".mozilla"]);
        let m = manifest(home.path(), ".mozilla/native-messaging-hosts");
        fs::create_dir_all(m.parent().unwrap()).unwrap();
        fs::write(&m, r#"{"name":"someone.else"}"#).unwrap();
        let w = home.path().join(".local/bin/worklens-browser-host-firefox");
        fs::create_dir_all(w.parent().unwrap()).unwrap();
        fs::write(&w, "#!/bin/sh\necho mine\n").unwrap();
        assert!(uninstall(home.path()).unwrap().is_empty());
        assert!(m.exists() && w.exists());
    }
}
