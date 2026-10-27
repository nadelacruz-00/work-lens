//! Every `warn!`/`error!` in the workspace's sources carries an error `code`
//! field (observability rule: a rescue logs a code the Diagnostics panel and
//! the troubleshooting guide can name).

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !matches!(
                name.as_str(),
                "tests" | "target" | "node_modules" | "telemetry"
            ) {
                rust_files(&path, out);
            }
        } else if name.ends_with(".rs") && name != "test_logs.rs" && name != "tests.rs" {
            out.push(path);
        }
    }
}

/// The text of each `tracing::warn!(...)` / `tracing::error!(...)` call.
fn calls(src: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for marker in ["tracing::warn!(", "tracing::error!("] {
        let mut from = 0;
        while let Some(at) = src[from..].find(marker) {
            let start = from + at + marker.len();
            let (mut depth, mut in_str, mut end) = (1, false, start);
            let bytes = src.as_bytes();
            while depth > 0 && end < bytes.len() {
                match bytes[end] {
                    b'\\' if in_str => end += 1,
                    b'"' => in_str = !in_str,
                    b'(' | b'[' | b'{' if !in_str => depth += 1,
                    b')' | b']' | b'}' if !in_str => depth -= 1,
                    _ => {}
                }
                end += 1;
            }
            let line = src[..start].matches('\n').count() + 1;
            found.push((line, src[start..end].to_owned()));
            from = end;
        }
    }
    found
}

fn has_code(call: &str) -> bool {
    let mut in_str = false;
    let mut top = String::new();
    let mut depth = 0;
    let mut prev = ' ';
    for c in call.chars() {
        match c {
            '"' if prev != '\\' => in_str = !in_str,
            '(' | '[' | '{' if !in_str => depth += 1,
            ')' | ']' | '}' if !in_str => depth -= 1,
            _ if !in_str && depth == 0 => top.push(c),
            _ => {}
        }
        prev = c;
    }
    top.split(',').any(|part| {
        let p = part.trim();
        p == "code" || p.starts_with("code =") || p.starts_with("code=")
    })
}

#[test]
fn every_warn_and_error_in_the_sources_has_a_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files);
    rust_files(&root.join("apps/desktop/src-tauri/src"), &mut files);
    assert!(files.len() > 20, "found {} files", files.len());
    let mut missing = Vec::new();
    for file in files {
        let src = std::fs::read_to_string(&file).expect("source");
        for (line, call) in calls(&src) {
            if !has_code(&call) {
                missing.push(format!("{}:{line}", file.display()));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "no `code` field at:\n{}",
        missing.join("\n")
    );
}
