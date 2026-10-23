//! Lenient parser for pass-1 model output (port of V1 `LlmJsonParser`).

use super::error::LlmError;
use super::types::LlmSummary;

/// Parse the model's content into a summary. Tolerates markdown fences and
/// prose around the JSON object.
pub fn parse_summary(content: Option<&str>) -> Result<LlmSummary, LlmError> {
    let content = match content {
        Some(c) if !c.trim().is_empty() => c,
        _ => return Err(LlmError::Empty),
    };
    let json = extract_json_object(content)
        .ok_or_else(|| LlmError::BadJson("no complete JSON object in response".into()))?;
    serde_json::from_str(json).map_err(|e| LlmError::BadJson(e.to_string()))
}

/// Return the first balanced top-level `{...}` object, ignoring braces inside
/// strings. A leading markdown fence is stripped first.
pub fn extract_json_object(content: &str) -> Option<&str> {
    let mut text = content.trim();
    if text.starts_with("```") {
        if let Some(nl) = text.find('\n') {
            text = &text[nl + 1..];
        }
        if let Some(close) = text.rfind("```") {
            text = &text[..close];
        }
        text = text.trim();
    }

    let start = text.find('{')?;
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for (i, c) in text[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[start..start + i + 1]);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // V1 ParsesPlainJson
    #[test]
    fn parses_plain_json() {
        let r = parse_summary(Some(
            r#"{"overview":"Did work","tasks":[{"title":"Fix bug"}]}"#,
        ))
        .unwrap();
        assert_eq!(r.overview.as_deref(), Some("Did work"));
        assert_eq!(r.tasks.len(), 1);
        assert_eq!(r.tasks[0].title.as_deref(), Some("Fix bug"));
    }

    // V1 StripsMarkdownFence
    #[test]
    fn strips_markdown_fence() {
        let c = "```json\n{\"overview\":\"Fenced\",\"tasks\":[]}\n```";
        let r = parse_summary(Some(c)).unwrap();
        assert_eq!(r.overview.as_deref(), Some("Fenced"));
    }

    // V1 IgnoresSurroundingProse
    #[test]
    fn ignores_surrounding_prose() {
        let c = r#"Here is the summary: {"overview":"Prose around","tasks":[]} I hope it helps."#;
        let r = parse_summary(Some(c)).unwrap();
        assert_eq!(r.overview.as_deref(), Some("Prose around"));
    }

    // V1 HandlesBracesInsideStrings
    #[test]
    fn handles_braces_inside_strings() {
        let c = r#"{"overview":"Used {curly} braces","tasks":[{"title":"Edit appsettings.json","details":["changed \"Logging\": { }"]}]}"#;
        let r = parse_summary(Some(c)).unwrap();
        assert_eq!(r.overview.as_deref(), Some("Used {curly} braces"));
        assert_eq!(r.tasks[0].details.len(), 1);
    }

    // V1 EmptyContent_Throws
    #[test]
    fn empty_content_is_empty_error() {
        assert_eq!(parse_summary(Some("")), Err(LlmError::Empty));
        assert_eq!(parse_summary(Some("  \n")), Err(LlmError::Empty));
        assert_eq!(parse_summary(None), Err(LlmError::Empty));
    }

    // V1 MalformedJson_Throws
    #[test]
    fn malformed_json_is_bad_json() {
        let r = parse_summary(Some("{\"overview\": \"unterminated\""));
        assert!(matches!(r, Err(LlmError::BadJson(_))));
    }

    #[test]
    fn no_json_is_bad_json() {
        let r = parse_summary(Some("I cannot help with that."));
        assert!(matches!(r, Err(LlmError::BadJson(_))));
    }

    #[test]
    fn invalid_object_is_bad_json() {
        let r = parse_summary(Some(r#"{"tasks":"nope"}"#));
        assert!(matches!(r, Err(LlmError::BadJson(_))));
    }

    #[test]
    fn extract_returns_first_balanced_object() {
        assert_eq!(
            extract_json_object(r#"x {"a":{"b":1}} {"c":2}"#),
            Some(r#"{"a":{"b":1}}"#)
        );
        assert_eq!(extract_json_object("no braces"), None);
        assert_eq!(extract_json_object("{\"a\":"), None);
    }

    #[test]
    fn non_ascii_content_is_sliced_on_boundaries() {
        let c = "résumé: {\"overview\":\"café ✓\",\"tasks\":[]} fin";
        let r = parse_summary(Some(c)).unwrap();
        assert_eq!(r.overview.as_deref(), Some("café ✓"));
    }
}
