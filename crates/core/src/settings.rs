//! App settings: one JSON row in `settings` under the key `app`, plus raw
//! text rows for small flags. No secrets live here (the API key stays in the
//! keystore). Every field has a default, so a field added later needs no
//! migration and a row written by an older build still loads.

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::store::{Store, StoreError};

const APP_KEY: &str = "app";

/// The user's settings (spec V1 defaults).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppSettings {
    pub model: String,
    pub fallback_models: Vec<String>,
    pub never_include: Vec<String>,
    pub capture_scale_percent: u32,
    pub capture_jpeg_quality: u32,
    pub capture_period_s: u32,
    pub spend_cap_usd: f64,
    pub weekly_capacity_hours: u32,
    pub close_toast_shown: bool,
    pub key_verified: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            model: "google/gemini-2.5-flash".to_string(),
            fallback_models: Vec::new(),
            never_include: Vec::new(),
            capture_scale_percent: 60,
            capture_jpeg_quality: 70,
            capture_period_s: 60,
            spend_cap_usd: 15.0,
            weekly_capacity_hours: 40,
            close_toast_shown: false,
            key_verified: false,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// A value is out of range; the message is the inline copy.
    #[error("{0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for SettingsError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(e.into())
    }
}

/// The most characters of a model id.
pub const MAX_MODEL_CHARS: usize = 200;
/// The most fallback models.
pub const MAX_FALLBACK_MODELS: usize = 5;

/// The bound counts characters (as the inline copy says), not bytes.
fn model_ok(m: &str) -> bool {
    !m.is_empty() && m.chars().count() <= MAX_MODEL_CHARS
}
fn fallbacks_ok(f: &[String]) -> bool {
    f.len() <= MAX_FALLBACK_MODELS && f.iter().all(|m| model_ok(m))
}
fn scale_ok(v: u32) -> bool {
    (10..=100).contains(&v)
}
fn quality_ok(v: u32) -> bool {
    (30..=95).contains(&v)
}
fn period_ok(v: u32) -> bool {
    (30..=300).contains(&v)
}
/// The smallest and largest spending cap, in dollars.
pub const MIN_CAP_USD: f64 = 0.01;
pub const MAX_CAP_USD: f64 = 10_000.0;
/// NaN and infinity fail the range test too.
fn cap_ok(v: f64) -> bool {
    (MIN_CAP_USD..=MAX_CAP_USD).contains(&v)
}
fn hours_ok(v: u32) -> bool {
    (1..=168).contains(&v)
}

impl AppSettings {
    /// Checks every bound; the first failure's inline message is returned.
    pub fn validate(&self) -> Result<(), SettingsError> {
        if self.model.trim().is_empty() {
            return Err(SettingsError::Invalid("Name a model"));
        }
        if !model_ok(&self.model) {
            return Err(SettingsError::Invalid("200 characters per model at most"));
        }
        if self.fallback_models.len() > MAX_FALLBACK_MODELS {
            return Err(SettingsError::Invalid("5 fallback models at most"));
        }
        if !fallbacks_ok(&self.fallback_models) {
            return Err(SettingsError::Invalid("200 characters per model at most"));
        }
        if !scale_ok(self.capture_scale_percent) {
            return Err(SettingsError::Invalid("10 to 100 percent"));
        }
        if !quality_ok(self.capture_jpeg_quality) {
            return Err(SettingsError::Invalid("30 to 95"));
        }
        if !period_ok(self.capture_period_s) {
            return Err(SettingsError::Invalid("30 to 300 seconds"));
        }
        if !cap_ok(self.spend_cap_usd) {
            return Err(SettingsError::Invalid(
                "Enter an amount from $0.01 to $10,000",
            ));
        }
        if !hours_ok(self.weekly_capacity_hours) {
            return Err(SettingsError::Invalid("1 to 168 hours"));
        }
        Ok(())
    }

    /// Replaces each out-of-range field with its default; whether any was.
    fn repair(&mut self) -> bool {
        let d = AppSettings::default();
        let mut changed = false;
        let mut fix = |ok: bool, apply: &mut dyn FnMut()| {
            if !ok {
                apply();
                changed = true;
            }
        };
        fix(model_ok(&self.model), &mut || self.model = d.model.clone());
        // A bad fallback entry is dropped (and the list cut to the most
        // allowed); the good ones stay.
        fix(fallbacks_ok(&self.fallback_models), &mut || {
            self.fallback_models.retain(|m| model_ok(m));
            self.fallback_models.truncate(MAX_FALLBACK_MODELS);
        });
        fix(scale_ok(self.capture_scale_percent), &mut || {
            self.capture_scale_percent = d.capture_scale_percent
        });
        fix(quality_ok(self.capture_jpeg_quality), &mut || {
            self.capture_jpeg_quality = d.capture_jpeg_quality
        });
        fix(period_ok(self.capture_period_s), &mut || {
            self.capture_period_s = d.capture_period_s
        });
        fix(cap_ok(self.spend_cap_usd), &mut || {
            self.spend_cap_usd = d.spend_cap_usd
        });
        fix(hours_ok(self.weekly_capacity_hours), &mut || {
            self.weekly_capacity_hours = d.weekly_capacity_hours
        });
        changed
    }
}

/// The stored settings; absent or unparsable gives the defaults, and an
/// out-of-range field gives that field's default. Warnings carry no values.
pub fn load(store: &Store) -> Result<AppSettings, StoreError> {
    let Some(text) = get_text(store, APP_KEY)? else {
        return Ok(AppSettings::default());
    };
    match serde_json::from_str::<AppSettings>(&text) {
        Ok(mut s) => {
            if s.repair() {
                tracing::warn!(
                    code = "settings_out_of_range",
                    "stored app settings had out-of-range fields; defaults used"
                );
            }
            Ok(s)
        }
        Err(_) => {
            tracing::warn!(
                code = "settings_unreadable",
                "stored app settings are unreadable; using the defaults"
            );
            Ok(AppSettings::default())
        }
    }
}

/// The stored settings read from the database file at `path`, opened
/// read-only: nothing is created, migrated or written (the doctor's bundle).
/// Absent or unparsable gives the defaults; an unreadable file is an error.
pub fn load_read_only(path: &std::path::Path) -> Result<AppSettings, StoreError> {
    let conn = crate::store::open_read_only(path)?;
    let text: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [APP_KEY],
            |r| r.get(0),
        )
        .optional()?;
    let mut s = text
        .and_then(|t| serde_json::from_str::<AppSettings>(&t).ok())
        .unwrap_or_default();
    s.repair();
    Ok(s)
}

/// Validates, then stores `s` as the one `app` row.
pub fn save(store: &Store, s: &AppSettings) -> Result<(), SettingsError> {
    s.validate()?;
    // Unreachable in practice: validated numbers are finite and the rest is
    // strings, bools and lists, which always serialise.
    let json = serde_json::to_string(s)
        .map_err(|_| StoreError::Corrupt("settings could not be serialised".into()))?;
    set_text(store, APP_KEY, &json)?;
    Ok(())
}

/// A raw text setting.
pub fn get_text(store: &Store, key: &str) -> Result<Option<String>, StoreError> {
    Ok(store
        .conn()
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

/// Stores a raw text setting, replacing any earlier value.
pub fn set_text(store: &Store, key: &str, value: &str) -> Result<(), StoreError> {
    store.conn().execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

/// Removes a raw text setting; whether one existed.
pub fn delete(store: &Store, key: &str) -> Result<bool, StoreError> {
    Ok(store
        .conn()
        .execute("DELETE FROM settings WHERE key = ?1", [key])?
        > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(store: &Store, json: &str) {
        store
            .conn()
            .execute(
                "INSERT OR REPLACE INTO settings(key, value) VALUES ('app', ?1)",
                [json],
            )
            .unwrap();
    }

    #[test]
    fn model_bounds_are_validated_in_one_place() {
        let ok = AppSettings::default();
        assert!(ok.validate().is_ok());
        let msg = |s: AppSettings| match s.validate() {
            Err(SettingsError::Invalid(m)) => m,
            other => panic!("{other:?}"),
        };
        let long = "m".repeat(MAX_MODEL_CHARS + 1);
        assert_eq!(
            msg(AppSettings {
                model: "  ".into(),
                ..ok.clone()
            }),
            "Name a model"
        );
        assert_eq!(
            msg(AppSettings {
                model: long.clone(),
                ..ok.clone()
            }),
            "200 characters per model at most"
        );
        assert_eq!(
            msg(AppSettings {
                fallback_models: vec![long],
                ..ok.clone()
            }),
            "200 characters per model at most"
        );
        assert_eq!(
            msg(AppSettings {
                fallback_models: (0..6).map(|i| format!("v/m{i}")).collect(),
                ..ok.clone()
            }),
            "5 fallback models at most"
        );
        let five = AppSettings {
            fallback_models: (0..5).map(|i| format!("v/m{i}")).collect(),
            ..ok
        };
        assert!(five.validate().is_ok());
    }

    #[test]
    fn settings_default_round_trip_and_unknown_keys() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(load(&store).unwrap(), AppSettings::default());
        let s = AppSettings {
            model: "vendor/other".into(),
            fallback_models: vec!["a/b".into()],
            never_include: vec!["bank".into()],
            capture_scale_percent: 80,
            capture_jpeg_quality: 50,
            capture_period_s: 120,
            spend_cap_usd: 3.5,
            weekly_capacity_hours: 30,
            close_toast_shown: true,
            key_verified: true,
        };
        save(&store, &s).unwrap();
        assert_eq!(load(&store).unwrap(), s);

        // An extra key is ignored; a missing key takes its default.
        raw(
            &store,
            r#"{"model":"x/y","futureField":1,"captureScalePercent":90}"#,
        );
        let loaded = load(&store).unwrap();
        assert_eq!(loaded.model, "x/y");
        assert_eq!(loaded.capture_scale_percent, 90);
        assert_eq!(loaded.capture_period_s, 60);
        assert_eq!(loaded.spend_cap_usd, 15.0);
    }

    #[test]
    fn settings_validate_bounds() {
        fn with(f: impl FnOnce(&mut AppSettings)) -> Result<(), SettingsError> {
            let mut s = AppSettings::default();
            f(&mut s);
            s.validate()
        }
        fn msg(r: Result<(), SettingsError>) -> Option<&'static str> {
            match r {
                Err(SettingsError::Invalid(m)) => Some(m),
                Err(e) => panic!("{e}"),
                Ok(()) => None,
            }
        }
        assert!(AppSettings::default().validate().is_ok());
        for (v, ok) in [(9, false), (10, true), (100, true), (101, false)] {
            let r = with(|s| s.capture_scale_percent = v);
            assert_eq!(r.is_ok(), ok, "scale {v}");
            if !ok {
                assert_eq!(msg(r), Some("10 to 100 percent"));
            }
        }
        for (v, ok) in [(29, false), (30, true), (95, true), (96, false)] {
            let r = with(|s| s.capture_jpeg_quality = v);
            assert_eq!(r.is_ok(), ok, "quality {v}");
            if !ok {
                assert_eq!(msg(r), Some("30 to 95"));
            }
        }
        for (v, ok) in [(29, false), (30, true), (300, true), (301, false)] {
            let r = with(|s| s.capture_period_s = v);
            assert_eq!(r.is_ok(), ok, "period {v}");
            if !ok {
                assert_eq!(msg(r), Some("30 to 300 seconds"));
            }
        }
        for (v, ok) in [
            (0.0, false),
            (-1.0, false),
            (0.005, false),
            (0.01, true),
            (10_000.0, true),
            (10_000.01, false),
            (f64::NAN, false),
            (f64::INFINITY, false),
        ] {
            let r = with(|s| s.spend_cap_usd = v);
            assert_eq!(r.is_ok(), ok, "cap {v}");
            if !ok {
                assert_eq!(msg(r), Some("Enter an amount from $0.01 to $10,000"));
            }
        }
        for (v, ok) in [(0, false), (1, true), (168, true), (169, false)] {
            let r = with(|s| s.weekly_capacity_hours = v);
            assert_eq!(r.is_ok(), ok, "hours {v}");
            if !ok {
                assert_eq!(msg(r), Some("1 to 168 hours"));
            }
        }
        assert_eq!(msg(with(|s| s.model = String::new())), Some("Name a model"));
        assert!(with(|s| s.model = "m".repeat(200)).is_ok());
        // The bound counts characters, not bytes.
        assert!(with(|s| s.model = "é".repeat(200)).is_ok());
        assert!(with(|s| s.fallback_models = vec!["é".repeat(200)]).is_ok());
        assert_eq!(
            msg(with(|s| s.model = "é".repeat(201))),
            Some("200 characters per model at most")
        );
        assert_eq!(
            msg(with(|s| s.model = "m".repeat(201))),
            Some("200 characters per model at most")
        );

        // save validates first and writes nothing on failure.
        let store = Store::open_in_memory().unwrap();
        let bad = AppSettings {
            capture_period_s: 5,
            ..AppSettings::default()
        };
        assert!(matches!(
            save(&store, &bad),
            Err(SettingsError::Invalid("30 to 300 seconds"))
        ));
        assert_eq!(get_text(&store, "app").unwrap(), None);
    }

    #[test]
    fn unparsable_settings_load_defaults() {
        let store = Store::open_in_memory().unwrap();
        raw(&store, r#"{"model":"x/y"}"#);
        assert_eq!(load(&store).unwrap().model, "x/y");
        raw(&store, "not json at all {");
        assert_eq!(load(&store).unwrap(), AppSettings::default());
        raw(&store, r#"{"captureScalePercent":"sixty"}"#);
        assert_eq!(load(&store).unwrap(), AppSettings::default());
    }

    #[test]
    fn out_of_range_stored_fields_load_as_their_defaults() {
        let store = Store::open_in_memory().unwrap();
        raw(
            &store,
            r#"{"model":"x/y","captureScalePercent":5,"captureJpegQuality":99,
                "capturePeriodS":1,"spendCapUsd":-3,"weeklyCapacityHours":0}"#,
        );
        let s = load(&store).unwrap();
        assert_eq!(s.model, "x/y", "valid fields are kept");
        assert_eq!(s.capture_scale_percent, 60);
        assert_eq!(s.capture_jpeg_quality, 70);
        assert_eq!(s.capture_period_s, 60);
        assert_eq!(s.spend_cap_usd, 15.0);
        assert_eq!(s.weekly_capacity_hours, 40);
        assert!(s.validate().is_ok());
        raw(&store, r#"{"model":""}"#);
        assert_eq!(load(&store).unwrap().model, AppSettings::default().model);
    }

    #[test]
    fn a_bad_stored_fallback_drops_only_that_entry() {
        let store = Store::open_in_memory().unwrap();
        let long = "m".repeat(MAX_MODEL_CHARS + 1);
        raw(
            &store,
            &format!(r#"{{"fallbackModels":["a/b","","{long}","c/d"]}}"#),
        );
        assert_eq!(load(&store).unwrap().fallback_models, vec!["a/b", "c/d"]);
        // Too many: the first five are kept.
        let seven: Vec<String> = (0..7).map(|i| format!("v/m{i}")).collect();
        raw(
            &store,
            &serde_json::json!({ "fallbackModels": seven }).to_string(),
        );
        let s = load(&store).unwrap();
        assert_eq!(s.fallback_models, seven[..5].to_vec());
        assert!(s.validate().is_ok());
    }

    #[test]
    fn text_settings_set_get_delete() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(get_text(&store, "k").unwrap(), None);
        set_text(&store, "k", "v1").unwrap();
        assert_eq!(get_text(&store, "k").unwrap().as_deref(), Some("v1"));
        set_text(&store, "k", "v2").unwrap();
        assert_eq!(get_text(&store, "k").unwrap().as_deref(), Some("v2"));
        assert!(delete(&store, "k").unwrap());
        assert!(!delete(&store, "k").unwrap());
        assert_eq!(get_text(&store, "k").unwrap(), None);
    }
}
