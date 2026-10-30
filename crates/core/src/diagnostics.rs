//! The diagnostics bundle: one zip a user can attach to a bug report.
//!
//! Entries (exactly these): `logs/<file>` for the newest seven
//! `worklens-YYYY-MM-DD.json` files of the log directory, `settings.json` (the app
//! settings without the never-include phrases, which are user content: only
//! `neverIncludeCount` is kept; no secret lives in settings, the API key is
//! only in the keystore, or `{"unavailable": "<reason>"}` when they could not
//! be read), `versions.json` and `doctor.txt` (the doctor output).

use std::path::{Path, PathBuf};

use crate::settings::AppSettings;

/// How many log files go into the bundle.
pub const LOG_FILES: usize = 7;

/// What goes into a bundle.
pub struct BundleSources<'a> {
    /// Directory holding `worklens-YYYY-MM-DD.json` files.
    pub log_dir: &'a Path,
    /// The settings, or why they could not be read (recorded in the bundle).
    pub settings: Result<&'a AppSettings, &'a str>,
    pub app_version: &'a str,
    /// The GNOME extension interface version this build expects.
    pub extension_interface: u32,
    /// The doctor's output, verbatim.
    pub doctor_output: &'a str,
}

#[derive(Debug, thiserror::Error)]
pub enum DiagnosticsError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("zip error: {0}")]
    Zip(String),
}

/// The newest [`LOG_FILES`] `worklens-YYYY-MM-DD.json` regular files of `dir`
/// (the date in the name orders them), newest first. A missing directory
/// yields none.
pub fn recent_logs(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = read
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(crate::telemetry::is_log_name)
        })
        .collect();
    files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    files.truncate(LOG_FILES);
    files
}

/// The settings as JSON without the never-include phrases (user content):
/// their count stays.
fn redacted_settings(settings: Result<&AppSettings, &str>) -> serde_json::Value {
    let settings = match settings {
        Ok(s) => s,
        Err(why) => return serde_json::json!({ "unavailable": why }),
    };
    let mut value = serde_json::to_value(settings)
        .unwrap_or_else(|_| serde_json::json!({ "unavailable": "not serialisable" }));
    if let Some(obj) = value.as_object_mut() {
        obj.remove("neverInclude");
        obj.insert(
            "neverIncludeCount".into(),
            settings.never_include.len().into(),
        );
    }
    value
}

fn zip_err(e: zip::result::ZipError) -> DiagnosticsError {
    DiagnosticsError::Zip(e.to_string())
}

/// Writes the bundle to `out_zip` (mode 0600 on Unix), replacing a file there.
pub fn bundle(out_zip: &Path, sources: &BundleSources<'_>) -> Result<(), DiagnosticsError> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(out_zip)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // An existing file keeps its old mode through open().
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o600);
    for path in recent_logs(sources.log_dir) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        zip.start_file(format!("logs/{name}"), opts)
            .map_err(zip_err)?;
        std::io::copy(&mut std::fs::File::open(&path)?, &mut zip)?;
    }
    let settings = redacted_settings(sources.settings);
    zip.start_file("settings.json", opts).map_err(zip_err)?;
    zip.write_all(settings.to_string().as_bytes())?;
    let versions = serde_json::json!({
        "app": sources.app_version,
        "extensionInterface": sources.extension_interface,
        "schema": crate::store::SCHEMA_VERSION,
    });
    zip.start_file("versions.json", opts).map_err(zip_err)?;
    zip.write_all(versions.to_string().as_bytes())?;
    zip.start_file("doctor.txt", opts).map_err(zip_err)?;
    zip.write_all(sources.doctor_output.as_bytes())?;
    zip.finish().map_err(zip_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    const CANARY: &str = "sk-or-CANARY-7f3a9c";

    fn entries(zip: &Path) -> Vec<(String, Vec<u8>)> {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
        let mut out = Vec::new();
        for i in 0..archive.len() {
            let mut f = archive.by_index(i).unwrap();
            let mut data = Vec::new();
            f.read_to_end(&mut data).unwrap();
            out.push((f.name().unwrap().into_owned(), data));
        }
        out.sort();
        out
    }

    fn write_logs(dir: &Path, days: &[&str]) {
        for d in days {
            std::fs::write(
                dir.join(format!("worklens-{d}.json")),
                format!("{{\"day\":\"{d}\"}}\n"),
            )
            .unwrap();
        }
    }

    #[test]
    fn only_the_newest_seven_matching_logs_are_selected() {
        let dir = tempfile::tempdir().unwrap();
        let days: Vec<String> = (1..=9).map(|d| format!("2026-10-{d:02}")).collect();
        let refs: Vec<&str> = days.iter().map(String::as_str).collect();
        write_logs(dir.path(), &refs);
        std::fs::write(dir.path().join("other.json"), "{}").unwrap();
        std::fs::write(dir.path().join("worklens-2026-10-10.txt"), "x").unwrap();
        std::fs::create_dir(dir.path().join("worklens-2026-10-11.json")).unwrap();
        let names: Vec<String> = recent_logs(dir.path())
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 7);
        assert_eq!(names[0], "worklens-2026-10-09.json");
        assert_eq!(names[6], "worklens-2026-10-03.json");
        assert!(recent_logs(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn names_that_only_look_like_logs_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        write_logs(dir.path(), &["2026-10-01"]);
        for name in [
            "worklens-notes.json",
            "worklens-2026-13-01.json",
            "worklens-2026-10-01-old.json",
        ] {
            std::fs::write(dir.path().join(name), "{}").unwrap();
        }
        let names: Vec<String> = recent_logs(dir.path())
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["worklens-2026-10-01.json"]);
    }

    #[test]
    fn the_bundle_has_exactly_the_expected_entries_and_no_secret() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        std::fs::create_dir(&logs).unwrap();
        write_logs(&logs, &["2026-10-01", "2026-10-02"]);
        std::fs::write(logs.join("notes.json"), CANARY).unwrap();
        let settings = AppSettings {
            never_include: vec![CANARY.to_owned(), "other phrase".to_owned()],
            fallback_models: vec!["a/b".to_owned()],
            ..AppSettings::default()
        };
        let out = dir.path().join("diag.zip");
        bundle(
            &out,
            &BundleSources {
                log_dir: &logs,
                settings: Ok(&settings),
                app_version: "1.2.3",
                extension_interface: 2,
                doctor_output: "ok schema: 3\n",
            },
        )
        .unwrap();
        let got = entries(&out);
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "doctor.txt",
                "logs/worklens-2026-10-01.json",
                "logs/worklens-2026-10-02.json",
                "settings.json",
                "versions.json"
            ]
        );
        for (name, data) in &got {
            assert!(
                !String::from_utf8_lossy(data).contains(CANARY),
                "{name} holds the canary"
            );
        }
        let stored: serde_json::Value =
            serde_json::from_slice(&got.iter().find(|(n, _)| n == "settings.json").unwrap().1)
                .unwrap();
        assert_eq!(stored["neverIncludeCount"], 2);
        assert!(stored.get("neverInclude").is_none());
        assert_eq!(stored["fallbackModels"][0], "a/b");
        let versions: serde_json::Value =
            serde_json::from_slice(&got.iter().find(|(n, _)| n == "versions.json").unwrap().1)
                .unwrap();
        assert_eq!(versions["app"], "1.2.3");
        assert_eq!(versions["extensionInterface"], 2);
        assert_eq!(versions["schema"], crate::store::SCHEMA_VERSION);
        let doctor = &got.iter().find(|(n, _)| n == "doctor.txt").unwrap().1;
        assert_eq!(doctor, b"ok schema: 3\n");
    }

    #[test]
    fn a_missing_log_dir_still_yields_a_bundle_and_the_file_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("diag.zip");
        let settings = AppSettings::default();
        bundle(
            &out,
            &BundleSources {
                log_dir: &dir.path().join("nope"),
                settings: Ok(&settings),
                app_version: "0",
                extension_interface: 2,
                doctor_output: "",
            },
        )
        .unwrap();
        assert_eq!(entries(&out).len(), 3);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn unreadable_settings_are_recorded_not_defaulted() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("diag.zip");
        bundle(
            &out,
            &BundleSources {
                log_dir: dir.path(),
                settings: Err("database is locked"),
                app_version: "0",
                extension_interface: 2,
                doctor_output: "",
            },
        )
        .unwrap();
        let got = entries(&out);
        let text = &got.iter().find(|(n, _)| n == "settings.json").unwrap().1;
        let v: serde_json::Value = serde_json::from_slice(text).unwrap();
        assert_eq!(v["unavailable"], "database is locked");
    }
}
