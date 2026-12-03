//! The backend's own settings: hidden apps and the idle threshold (the GNOME
//! extension kept these in GSettings). One JSON file, 0600, written
//! atomically: `{"hiddenApps": [..], "idleThresholdMinutes": n}`.
//!
//! A missing file gives the defaults. A file that cannot be read or parsed
//! also gives the defaults, plus an error for the log: the hidden list is
//! then empty, but WorkLens itself stays hidden by bundle id.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use worklens_platform::{ExtensionSettings, ExtensionSettingsPatch};

use crate::tracker::{IDLE_MINUTES_DEFAULT, IDLE_MINUTES_MAX, IDLE_MINUTES_MIN, OWN_BUNDLE_ID};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    hidden_apps: Vec<String>,
    idle_threshold_minutes: u32,
}

/// The defaults: nothing hidden but WorkLens, idle after 5 minutes.
pub fn defaults() -> ExtensionSettings {
    ExtensionSettings {
        hidden_apps: Vec::new(),
        idle_threshold_minutes: IDLE_MINUTES_DEFAULT,
    }
}

fn clean(mut s: ExtensionSettings) -> ExtensionSettings {
    s.hidden_apps.retain(|a| {
        let a = a.trim();
        !a.is_empty() && !a.eq_ignore_ascii_case(OWN_BUNDLE_ID)
    });
    s.hidden_apps.dedup();
    s.idle_threshold_minutes = s
        .idle_threshold_minutes
        .clamp(IDLE_MINUTES_MIN, IDLE_MINUTES_MAX);
    s
}

/// Reads `path`. `Err` carries the defaults and a message (no file content).
pub fn load(path: &Path) -> Result<ExtensionSettings, (ExtensionSettings, String)> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(defaults()),
        Err(e) => return Err((defaults(), e.to_string())),
    };
    match serde_json::from_str::<File>(&text) {
        Ok(f) => Ok(clean(ExtensionSettings {
            hidden_apps: f.hidden_apps,
            idle_threshold_minutes: f.idle_threshold_minutes,
        })),
        Err(e) => Err((defaults(), format!("unreadable settings: {e}"))),
    }
}

/// `current` with `patch` applied. An idle threshold outside 1..=30 is an
/// error, as it was for the extension.
pub fn apply(
    current: &ExtensionSettings,
    patch: &ExtensionSettingsPatch,
) -> Result<ExtensionSettings, String> {
    if let Some(m) = patch.idle_threshold_minutes
        && !(IDLE_MINUTES_MIN..=IDLE_MINUTES_MAX).contains(&m)
    {
        return Err(format!("idle threshold {m} outside 1..=30"));
    }
    let mut next = current.clone();
    if let Some(apps) = &patch.hidden_apps {
        next.hidden_apps = apps.clone();
    }
    if let Some(m) = patch.idle_threshold_minutes {
        next.idle_threshold_minutes = m;
    }
    Ok(clean(next))
}

/// Writes `settings` to `path` (0600, through a temp file and a rename).
pub fn save(path: &Path, settings: &ExtensionSettings) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    worklens_core::paths::ensure_private_dir(dir)?;
    let body = serde_json::to_vec_pretty(&File {
        hidden_apps: settings.hidden_apps.clone(),
        idle_threshold_minutes: settings.idle_threshold_minutes,
    })
    .map_err(std::io::Error::other)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&body)?;
    tmp.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(&dir.path().join("s.json")).unwrap(), defaults());
    }

    #[test]
    fn a_saved_file_round_trips_private_and_clean() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/s.json");
        let patch = ExtensionSettingsPatch {
            hidden_apps: Some(vec![
                "com.apple.Notes".into(),
                OWN_BUNDLE_ID.into(),
                " ".into(),
            ]),
            idle_threshold_minutes: Some(12),
        };
        let next = apply(&defaults(), &patch).unwrap();
        save(&path, &next).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.hidden_apps, ["com.apple.Notes"]);
        assert_eq!(back.idle_threshold_minutes, 12);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn a_bad_threshold_is_refused_and_a_partial_patch_keeps_the_rest() {
        let cur = ExtensionSettings {
            hidden_apps: vec!["a".into()],
            idle_threshold_minutes: 5,
        };
        for bad in [0, 31] {
            let p = ExtensionSettingsPatch {
                hidden_apps: None,
                idle_threshold_minutes: Some(bad),
            };
            assert!(apply(&cur, &p).is_err());
        }
        let p = ExtensionSettingsPatch {
            hidden_apps: None,
            idle_threshold_minutes: Some(30),
        };
        let next = apply(&cur, &p).unwrap();
        assert_eq!(next.hidden_apps, ["a"]);
        assert_eq!(next.idle_threshold_minutes, 30);
    }

    #[test]
    fn a_corrupt_file_gives_the_defaults_and_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        fs::write(&path, "{nope").unwrap();
        let (d, why) = load(&path).unwrap_err();
        assert_eq!(d, defaults());
        assert!(why.contains("unreadable"));
    }
}
