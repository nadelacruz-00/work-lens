//! Lenient parser for pass-1 model output (port of V1 `LlmJsonParser`).

use super::error::LlmError;
use serde_json::Value;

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
    let mut value: Value =
        serde_json::from_str(&sanitize(json)).map_err(|e| LlmError::bad_json(&e))?;
    remap_keys(&mut value, SUMMARY_KEYS);
    if let Some(Value::Array(tasks)) = value.get_mut("tasks") {
        for task in tasks {
            remap_keys(task, TASK_KEYS);
        }
    }
    serde_json::from_value(value).map_err(|e| LlmError::bad_json(&e))
}

const SUMMARY_KEYS: &[&str] = &["overview", "tasks"];
const TASK_KEYS: &[&str] = &[
    "title",
    "category",
    "apps",
    "details",
    "fromFrame",
    "toFrame",
    "startTime",
    "endTime",
    "confidence",
];

/// V1 `PropertyNameCaseInsensitive`: rename keys that match a known name
/// ignoring case to the canonical camelCase spelling.
fn remap_keys(value: &mut Value, known: &[&str]) {
    let Value::Object(map) = value else { return };
    let renames: Vec<(String, &str)> = map
        .keys()
        .filter_map(|k| {
            known
                .iter()
                .find(|c| c.eq_ignore_ascii_case(k) && **c != k.as_str())
                .map(|c| (k.clone(), *c))
        })
        .collect();
    for (old, new) in renames {
        if let Some(v) = map.remove(&old) {
            map.entry(new.to_string()).or_insert(v);
        }
    }
}

/// Remove `//` and `/* */` comments and trailing commas outside strings
/// (V1 `ReadCommentHandling.Skip` + `AllowTrailingCommas`).
pub(crate) fn sanitize(json: &str) -> String {
    let chars: Vec<char> = json.chars().collect();
    let mut out = String::with_capacity(json.len());
    let (mut i, mut in_string, mut escaped) = (0, false, false);
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match (c, chars.get(i + 1)) {
            ('"', _) => {
                in_string = true;
                out.push(c);
                i += 1;
            }
            ('/', Some('/')) => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            ('/', Some('*')) => {
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i += 2;
                out.push(' ');
            }
            (',', _) => {
                // Drop the comma when the next significant char closes a container.
                let mut j = i + 1;
                loop {
                    match (chars.get(j), chars.get(j + 1)) {
                        (Some(w), _) if w.is_whitespace() => j += 1,
                        (Some('/'), Some('/')) => {
                            while j < chars.len() && chars[j] != '\n' {
                                j += 1;
                            }
                        }
                        (Some('/'), Some('*')) => {
                            j += 2;
                            while j < chars.len()
                                && !(chars[j] == '*' && chars.get(j + 1) == Some(&'/'))
                            {
                                j += 1;
                            }
                            j += 2;
                        }
                        _ => break,
                    }
                }
                if !matches!(chars.get(j), Some('}' | ']')) {
                    out.push(',');
                }
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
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
    let mut comment_end = 0;
    let bytes = text.as_bytes();
    for (i, c) in text[start..].char_indices() {
        let abs = start + i;
        if abs < comment_end {
            continue;
        }
        if !in_string && c == '/' {
            match bytes.get(abs + 1) {
                Some(b'/') => {
                    comment_end = text[abs..].find('\n').map_or(text.len(), |n| abs + n);
                    continue;
                }
                Some(b'*') => {
                    comment_end = text[abs + 2..]
                        .find("*/")
                        .map_or(text.len(), |n| abs + 4 + n);
                    continue;
                }
                _ => {}
            }
        }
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

    #[test]
    fn type_errors_do_not_quote_model_text() {
        let e =
            parse_summary(Some(r#"{"tasks":[{"fromFrame":"Acme Secret Project"}]}"#)).unwrap_err();
        assert!(matches!(e, LlmError::BadJson(_)), "{e:?}");
        assert!(!e.to_string().contains("Acme"), "{e}");
    }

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
    fn property_names_are_case_insensitive() {
        let c =
            r#"{"Overview":"O","TASKS":[{"Title":"T","FROMFRAME":3,"toframe":5,"Apps":["a"]}]}"#;
        let r = parse_summary(Some(c)).unwrap();
        assert_eq!(r.overview.as_deref(), Some("O"));
        let t = &r.tasks[0];
        assert_eq!(t.title.as_deref(), Some("T"));
        assert_eq!((t.from_frame, t.to_frame), (Some(3), Some(5)));
        assert_eq!(t.apps, vec!["a".to_string()]);
    }

    #[test]
    fn trailing_commas_are_accepted() {
        let c = r#"{"overview":"O","tasks":[{"title":"T","apps":["a","b",],},],}"#;
        let r = parse_summary(Some(c)).unwrap();
        assert_eq!(r.tasks[0].apps.len(), 2);
    }

    #[test]
    fn line_and_block_comments_are_skipped() {
        let c = "{ // lead\n \"overview\": \"O\", /* mid { */ \"tasks\": [] // tail }\n}";
        let r = parse_summary(Some(c)).unwrap();
        assert_eq!(r.overview.as_deref(), Some("O"));
    }

    #[test]
    fn comment_markers_inside_strings_are_preserved() {
        let c = r#"{"tasks":[{"title":"a // b","details":["c /* d */ e", "http://x,]"]}]}"#;
        let r = parse_summary(Some(c)).unwrap();
        assert_eq!(r.tasks[0].title.as_deref(), Some("a // b"));
        assert_eq!(r.tasks[0].details, vec!["c /* d */ e", "http://x,]"]);
    }

    #[test]
    fn null_elements_in_apps_and_details_are_dropped() {
        let c = r#"{"tasks":[{"apps":[null,"a"],"details":["x",null]}]}"#;
        let r = parse_summary(Some(c)).unwrap();
        assert_eq!(r.tasks[0].apps, vec!["a"]);
        assert_eq!(r.tasks[0].details, vec!["x"]);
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
