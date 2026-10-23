//! Fixture days: a day of sessions, frames, tasks and events as JSON (plan D10).
//!
//! Real days come from a V1 database and stay in `fixtures/private/`; only
//! anonymised copies (see [`crate::anonymise`]) are committed.

use crate::time::Millis;
pub mod synth;

use serde::{Deserialize, Serialize};

/// Current fixture schema version.
pub const SCHEMA: u32 = 1;

fn default_schema() -> u32 {
    SCHEMA
}

/// One recorded day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureDay {
    #[serde(default = "default_schema")]
    pub schema: u32,
    /// Local calendar day, `YYYY-MM-DD`.
    pub day: String,
    pub tz_offset_minutes: i32,
    pub sessions: Vec<FixtureSession>,
    pub frames: Vec<FixtureFrame>,
    pub tasks: Vec<FixtureTask>,
    #[serde(default)]
    pub events: Vec<FixtureEvent>,
    #[serde(default)]
    pub projects: Vec<FixtureProject>,
    #[serde(default)]
    pub yesterday_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureSession {
    pub id: i64,
    pub started_at_ms: Millis,
    pub ended_at_ms: Option<Millis>,
    pub model: Option<String>,
    pub cost_usd: Option<f64>,
    pub overview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureFrame {
    pub session_id: i64,
    pub captured_at_ms: Millis,
    pub app: String,
    pub window: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureTask {
    pub session_id: i64,
    pub start_ms: Millis,
    pub end_ms: Millis,
    pub title: String,
    pub category: String,
    pub apps: Vec<String>,
    pub details: Vec<String>,
    pub confidence: Option<f64>,
}

/// Mirror of the `events` table columns minus ids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureEvent {
    pub source: String,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub url: Option<String>,
    pub profile: Option<String>,
    pub project_id: Option<i64>,
    pub started_at_ms: Millis,
    pub ended_at_ms: Option<Millis>,
    pub hidden: bool,
    pub hidden_reason: Option<String>,
    pub afk: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureProject {
    pub id: i64,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialises_camel_case_with_schema_one() {
        let day = FixtureDay {
            schema: SCHEMA,
            day: "2026-03-02".into(),
            tz_offset_minutes: 60,
            sessions: vec![],
            frames: vec![],
            tasks: vec![],
            events: vec![],
            projects: vec![],
            yesterday_ref: None,
        };
        let json = serde_json::to_value(&day).unwrap();
        assert_eq!(json["schema"], 1);
        assert_eq!(json["tzOffsetMinutes"], 60);
        assert!(json.get("yesterdayRef").is_some());
        let back: FixtureDay = serde_json::from_value(json).unwrap();
        assert_eq!(back, day);
    }
}
