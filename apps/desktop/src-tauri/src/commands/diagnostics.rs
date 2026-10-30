//! Settings > Diagnostics: the counters, the last errors and the status of
//! each component in one read, and the diagnostics bundle written where the
//! save dialog chose. Every string here is already redacted (the ring
//! redacts on write); the panel's words live in `copy.ts`.

use std::path::{Path, PathBuf};

use serde::Serialize;
use worklens_core::diagnostics::{self, BundleSources};
use worklens_core::telemetry::{CountersSnapshot, ErrorRecord, counters, last_errors};

use crate::commands::setup::extension_state;
use crate::core::AppCore;
use crate::error::CommandError;
use crate::notices::{Condition, NoticePayload};

/// How many errors the panel lists.
pub const ERRORS_SHOWN: usize = 20;

/// Export's copy for a path that is not absolute (mirrored in `copy.ts` as
/// `settings.diagnostics.pathFull`).
pub const BUNDLE_PATH_FULL: &str = "Choose where to save the bundle";
/// ... and for another extension than `.zip` (`settings.diagnostics.pathZip`).
pub const BUNDLE_PATH_ZIP: &str = "Save the bundle as a .zip file";

/// The state of each component, as codes the panel words.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ComponentsView {
    /// "connected" | "missing" | "not_paired" | "too_old" | "unsupported"
    pub extension: &'static str,
    /// The extension interface this build speaks (`None` off GNOME).
    pub extension_interface: Option<u32>,
    /// The interface the extension reported while it is too old.
    pub extension_found: Option<u32>,
    /// "connected" | "outdated" | "not_connected" | "no_listener"
    pub helper: &'static str,
    /// Browser families with a host connected, sorted.
    pub helper_browsers: Vec<String>,
    /// "ok" | "locked"
    pub keystore: &'static str,
    /// "ok" | "full"
    pub disk: &'static str,
    /// The database schema version (the open database is at it).
    pub schema: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsView {
    pub app_version: &'static str,
    pub counters: CountersSnapshot,
    /// Newest first, at most [`ERRORS_SHOWN`].
    pub errors: Vec<ErrorRecord>,
    pub components: ComponentsView,
}

#[cfg(target_os = "linux")]
fn extension_interface() -> Option<u32> {
    Some(worklens_platform_linux_gnome::protocol::INTERFACE_VERSION)
}

#[cfg(not(target_os = "linux"))]
fn extension_interface() -> Option<u32> {
    None
}

fn components(core: &AppCore) -> ComponentsView {
    let (extension, _) = extension_state(core);
    let extension_found = match core.notices.payload(Condition::Extension) {
        Some(NoticePayload::Extension { found, .. }) if extension == "too_old" => found,
        _ => None,
    };
    let helper_browsers = core.connected_browsers();
    let helper = if core.notices.is_active(Condition::BrowserLink) {
        "no_listener"
    } else if core.notices.is_active(Condition::HelperOutdated) {
        "outdated"
    } else if helper_browsers.is_empty() {
        "not_connected"
    } else {
        "connected"
    };
    let flag = |c: Condition, on: &'static str| {
        if core.notices.is_active(c) { on } else { "ok" }
    };
    ComponentsView {
        extension,
        extension_interface: extension_interface(),
        extension_found,
        helper,
        helper_browsers,
        keystore: flag(Condition::KeystoreLocked, "locked"),
        disk: flag(Condition::DiskFull, "full"),
        schema: worklens_core::store::SCHEMA_VERSION,
    }
}

/// The counters, the newest errors and the component status. Reads only.
pub async fn get_diagnostics(core: &AppCore) -> Result<DiagnosticsView, CommandError> {
    let mut errors = last_errors().snapshot();
    errors.reverse();
    errors.truncate(ERRORS_SHOWN);
    Ok(DiagnosticsView {
        app_version: env!("CARGO_PKG_VERSION"),
        counters: counters().snapshot(),
        errors,
        components: components(core),
    })
}

/// The bundle's `doctor.txt` from inside the app: the same components the
/// panel shows (the `worklens doctor` CLI is not run).
fn status_report(c: &ComponentsView) -> String {
    let interface = c
        .extension_interface
        .map_or_else(|| "none".to_owned(), |v| v.to_string());
    let found = c
        .extension_found
        .map_or_else(String::new, |v| format!(", found {v}"));
    let browsers = if c.helper_browsers.is_empty() {
        String::new()
    } else {
        format!(" ({})", c.helper_browsers.join(", "))
    };
    format!(
        "In-app status (the app's view; run `worklens doctor` for the CLI checks)\n\
         extension: {} (interface {interface}{found})\n\
         browser-helper: {}{browsers}\n\
         keystore: {}\n\
         disk: {}\n\
         database: schema {}\n",
        c.extension, c.helper, c.keystore, c.disk, c.schema
    )
}

/// The file the bundle goes to: `path` must be absolute; with no extension
/// `.zip` is appended; any extension but `zip` (any case) is refused.
fn bundle_path(path: PathBuf) -> Result<PathBuf, CommandError> {
    if !path.is_absolute() {
        return Err(CommandError::validation(BUNDLE_PATH_FULL));
    }
    match path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
    {
        None => {
            let mut name = path.into_os_string();
            name.push(".zip");
            Ok(PathBuf::from(name))
        }
        Some(ext) if ext == "zip" => Ok(path),
        Some(_) => Err(CommandError::validation(BUNDLE_PATH_ZIP)),
    }
}

/// Writes the diagnostics bundle (mode 0600) to `path` (the save dialog's
/// choice, checked by [`bundle_path`]) from the logs in `log_dir` (`None`:
/// no log file, the bundle has no logs).
pub async fn export_diagnostics(
    core: &AppCore,
    path: PathBuf,
    log_dir: Option<PathBuf>,
) -> Result<(), CommandError> {
    let path = bundle_path(path)?;
    let settings = core.settings.get();
    let report = status_report(&components(core));
    let extension_interface = extension_interface().unwrap_or(0);
    tokio::task::spawn_blocking(move || {
        // A missing directory yields no logs.
        let log_dir = log_dir.unwrap_or_default();
        diagnostics::bundle(
            &path,
            &BundleSources {
                log_dir: Path::new(&log_dir),
                settings: Ok(&settings),
                app_version: env!("CARGO_PKG_VERSION"),
                extension_interface,
                doctor_output: &report,
            },
        )
    })
    .await
    .map_err(|_| CommandError::new("internal"))?
    .map_err(|e| {
        tracing::warn!(code = "io", error = %e, "diagnostics bundle failed");
        CommandError::new("io")
    })?;
    tracing::info!("diagnostics bundle written");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::testing::TestCore;

    /// The ring is process-wide: the tests that read it take turns.
    static RING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn entries(zip: &Path) -> Vec<(String, String)> {
        let file = std::fs::File::open(zip).expect("zip");
        let mut archive = zip::ZipArchive::new(file).expect("archive");
        let mut out = Vec::new();
        for i in 0..archive.len() {
            let mut f = archive.by_index(i).expect("entry");
            let mut text = String::new();
            f.read_to_string(&mut text).expect("utf8");
            out.push((f.name().unwrap().into_owned(), text));
        }
        out.sort();
        out
    }

    #[tokio::test]
    async fn diagnostics_reads_counters_errors_and_component_status() {
        let _ring = RING.lock().await;
        let t = TestCore::build();
        let before = counters().snapshot().frames_captured;
        counters().frames_captured.inc();
        last_errors().push_with("diag_probe", "diagnostics probe", Some("cause"));
        let v = get_diagnostics(&t.core).await.expect("diagnostics");
        assert!(v.counters.frames_captured > before);
        assert!(v.errors.len() <= ERRORS_SHOWN);
        let newest = v
            .errors
            .iter()
            .find(|e| e.code == "diag_probe")
            .expect("probe error listed");
        assert_eq!(newest.message, "diagnostics probe");
        assert_eq!(newest.error.as_deref(), Some("cause"));
        let c = &v.components;
        assert_eq!(c.extension, "connected");
        assert_eq!((c.keystore, c.disk), ("ok", "ok"));
        assert_eq!(c.helper, "not_connected");
        assert_eq!(c.schema, worklens_core::store::SCHEMA_VERSION);
        assert_eq!(v.app_version, env!("CARGO_PKG_VERSION"));
        let json = serde_json::to_value(&v).expect("json");
        assert!(json["components"]["helperBrowsers"].is_array());
        assert!(json["counters"]["extension_relinks"].is_u64());
    }

    #[tokio::test]
    async fn the_errors_are_newest_first_and_capped() {
        let _ring = RING.lock().await;
        let t = TestCore::build();
        for i in 0..25 {
            last_errors().push("diag_cap", &format!("cap {i}"));
        }
        let v = get_diagnostics(&t.core).await.expect("diagnostics");
        assert_eq!(v.errors.len(), ERRORS_SHOWN);
        let ours: Vec<&str> = v
            .errors
            .iter()
            .filter(|e| e.code == "diag_cap")
            .map(|e| e.message.as_str())
            .collect();
        assert_eq!(ours.first(), Some(&"cap 24"));
    }

    #[tokio::test]
    async fn component_status_follows_the_notices() {
        let t = TestCore::build();
        t.core.notices.set(
            Condition::Extension,
            NoticePayload::Extension {
                state: "too_old",
                need: Some(2),
                found: Some(1),
            },
        );
        t.core
            .notices
            .set(Condition::KeystoreLocked, NoticePayload::None);
        t.core.notices.set(Condition::DiskFull, NoticePayload::None);
        t.core
            .notices
            .set(Condition::HelperOutdated, NoticePayload::None);
        let c = get_diagnostics(&t.core).await.expect("diag").components;
        assert_eq!((c.extension, c.extension_found), ("too_old", Some(1)));
        assert_eq!(
            (c.keystore, c.disk, c.helper),
            ("locked", "full", "outdated")
        );
        t.core.notices.clear(Condition::HelperOutdated);
        t.core.helper_connected(1, "firefox".into(), false);
        let c = get_diagnostics(&t.core).await.expect("diag").components;
        assert_eq!(c.helper, "connected");
        assert_eq!(c.helper_browsers, ["firefox"]);
        t.core
            .notices
            .set(Condition::BrowserLink, NoticePayload::None);
        let c = get_diagnostics(&t.core).await.expect("diag").components;
        assert_eq!(c.helper, "no_listener");
    }

    #[tokio::test]
    async fn export_writes_a_private_bundle_with_logs_and_status() {
        let t = TestCore::build();
        let logs = tempfile::tempdir().expect("logs");
        std::fs::write(logs.path().join("worklens-2026-10-20.json"), "{}\n").expect("log");
        let out = tempfile::tempdir().expect("out");
        let path = out.path().join("worklens-diagnostics-2026-10-20.zip");
        export_diagnostics(&t.core, path.clone(), Some(logs.path().to_owned()))
            .await
            .expect("export");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let got = entries(&path);
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "doctor.txt",
                "logs/worklens-2026-10-20.json",
                "settings.json",
                "versions.json"
            ]
        );
        let doctor = &got[0].1;
        assert!(doctor.contains("extension: connected"), "{doctor}");
        assert!(doctor.contains("keystore: ok"), "{doctor}");
        assert!(doctor.contains("database: schema"), "{doctor}");
    }

    #[tokio::test]
    async fn export_without_a_log_dir_still_writes_a_bundle() {
        let t = TestCore::build();
        let out = tempfile::tempdir().expect("out");
        export_diagnostics(&t.core, out.path().join("bundle"), None)
            .await
            .expect("export");
        assert!(out.path().join("bundle.zip").exists(), ".zip appended");
    }

    #[tokio::test]
    async fn export_refuses_relative_paths_and_other_extensions() {
        let t = TestCore::build();
        let dir = tempfile::tempdir().expect("dir");
        let err = export_diagnostics(&t.core, PathBuf::from("bundle.zip"), None)
            .await
            .expect_err("relative");
        assert_eq!(
            (err.code, err.message.as_str()),
            ("validation", BUNDLE_PATH_FULL)
        );
        for bad in ["bundle.json", "bundle.zip.exe", "notes.txt"] {
            let err = export_diagnostics(&t.core, dir.path().join(bad), None)
                .await
                .expect_err(bad);
            assert_eq!(
                (err.code, err.message.as_str()),
                ("validation", BUNDLE_PATH_ZIP),
                "{bad}"
            );
            assert!(!dir.path().join(bad).exists());
        }
        export_diagnostics(&t.core, dir.path().join("UPPER.ZIP"), None)
            .await
            .expect("any case");
    }

    #[test]
    fn the_refusal_copies_are_mirrored_in_copy_ts() {
        let copy_ts = include_str!("../../../src/copy.ts");
        for s in [BUNDLE_PATH_FULL, BUNDLE_PATH_ZIP] {
            assert!(copy_ts.contains(&format!("\"{s}\"")), "{s}");
        }
    }
}
