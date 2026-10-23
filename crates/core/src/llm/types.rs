//! Shared LLM request/response types. Wire format is camelCase (V1 compatible).

use serde::{Deserialize, Deserializer, Serialize};

/// One task reported by the model (V1 `LlmTaskDto`). Everything is optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LlmTask {
    pub title: Option<String>,
    pub category: Option<String>,
    #[serde(deserialize_with = "strings_lenient")]
    pub apps: Vec<String>,
    #[serde(deserialize_with = "strings_lenient")]
    pub details: Vec<String>,
    pub from_frame: Option<i32>,
    pub to_frame: Option<i32>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub confidence: Option<f64>,
}

/// Pass-1 model output (V1 `LlmSummaryDto`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LlmSummary {
    pub overview: Option<String>,
    /// `null` becomes empty and `null` entries are dropped, as in V1.
    #[serde(deserialize_with = "tasks_lenient")]
    pub tasks: Vec<LlmTask>,
}

/// Per-frame annotation embedded (JSON-encoded) in the user text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameAnnotation {
    pub frame: u32,
    pub timestamp: String,
    pub app: String,
    pub window: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct LlmImage {
    pub jpeg: Vec<u8>,
    pub annotation: String,
}

impl std::fmt::Debug for LlmImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmImage")
            .field("jpeg_len", &self.jpeg.len())
            .field("annotation", &self.annotation)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LlmRequest {
    pub model: String,
    pub fallback_models: Vec<String>,
    pub system_prompt: String,
    pub user_text: String,
    pub images: Vec<LlmImage>,
    pub json_mode: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LlmUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LlmCompletion {
    pub content: String,
    pub model: String,
    pub usage: LlmUsage,
}

fn strings_lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let raw = Option::<Vec<Option<String>>>::deserialize(d)?;
    Ok(raw.unwrap_or_default().into_iter().flatten().collect())
}

fn tasks_lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<LlmTask>, D::Error> {
    let raw = Option::<Vec<Option<LlmTask>>>::deserialize(d)?;
    Ok(raw.unwrap_or_default().into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_object_defaults() {
        let s: LlmSummary = serde_json::from_str("{}").unwrap();
        assert_eq!(s, LlmSummary::default());
    }

    #[test]
    fn camel_case_and_null_tolerance() {
        let s: LlmSummary = serde_json::from_str(
            r#"{"overview":null,"tasks":[null,{"title":"T","fromFrame":2,"toFrame":4,"startTime":"09:00","apps":null,"confidence":0.5}]}"#,
        )
        .unwrap();
        assert_eq!(s.tasks.len(), 1);
        let t = &s.tasks[0];
        assert_eq!((t.from_frame, t.to_frame), (Some(2), Some(4)));
        assert_eq!(t.start_time.as_deref(), Some("09:00"));
        assert!(t.apps.is_empty() && t.details.is_empty());
        assert_eq!(t.confidence, Some(0.5));
    }

    #[test]
    fn null_tasks_become_empty() {
        let s: LlmSummary = serde_json::from_str(r#"{"tasks":null}"#).unwrap();
        assert!(s.tasks.is_empty());
    }
}
