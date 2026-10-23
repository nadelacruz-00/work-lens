//! EOD draft data model (JSON wire format is camelCase).

use serde::{Deserialize, Serialize};

/// A project the user can attribute work to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
}

/// One bullet of the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EodItem {
    pub text: String,
    pub project_id: Option<i64>,
}

/// A structured end-of-day report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EodDraft {
    pub done: Vec<EodItem>,
    pub in_progress: Vec<EodItem>,
    pub up_next: Vec<EodItem>,
}

impl EodDraft {
    /// True when no section has any item.
    pub fn is_empty(&self) -> bool {
        self.done.is_empty() && self.in_progress.is_empty() && self.up_next.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialises_camel_case() {
        let d = EodDraft {
            done: vec![EodItem {
                text: "a".into(),
                project_id: Some(3),
            }],
            in_progress: vec![],
            up_next: vec![EodItem {
                text: "b".into(),
                project_id: None,
            }],
        };
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "done": [{"text": "a", "projectId": 3}],
                "inProgress": [],
                "upNext": [{"text": "b", "projectId": null}]
            })
        );
        let back: EodDraft = serde_json::from_value(v).unwrap();
        assert_eq!(back, d);
        assert!(!d.is_empty());
        assert!(EodDraft::default().is_empty());
    }
}
