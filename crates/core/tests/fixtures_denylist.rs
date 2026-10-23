//! CI leak guard (plan D10): no denylisted phrase may appear in committed fixtures.

// Test-only helpers may panic; the deny lints guard production code in src/.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use worklens_core::leak::{Denylist, entry_for};

/// Phrase whose digest ships in `fixtures/denylist.txt` so the guard can prove it fires.
const CANARY: &str = "worklens canary never commit";

fn repo_fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

/// `path` relative to `root`, joined with `/` on every platform.
fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap()
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Every (file, line, phrase) under `dir`, skipping `private/` and the denylist itself.
fn scan_tree(dir: &Path, denylist: &Denylist) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != "private" {
                    stack.push(path);
                }
                continue;
            }
            if name == "denylist.txt" {
                continue;
            }
            let bytes = fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            for hit in denylist.scan(&text) {
                found.push(format!(
                    "{}:{}: {}",
                    relative(dir, &path),
                    hit.line,
                    hit.phrase
                ));
            }
        }
    }
    found
}

fn committed_denylist() -> Denylist {
    let text = fs::read_to_string(repo_fixtures().join("denylist.txt"))
        .expect("fixtures/denylist.txt must exist");
    Denylist::parse(&text).unwrap()
}

#[test]
fn denylist_contains_the_canary() {
    let canary_only = Denylist::parse(&entry_for(CANARY).unwrap()).unwrap();
    let committed = committed_denylist();
    assert!(
        !canary_only.scan(CANARY).is_empty() && !committed.scan(CANARY).is_empty(),
        "fixtures/denylist.txt must keep the canary entry {}",
        entry_for(CANARY).unwrap()
    );
}

#[test]
fn guard_fires_on_a_planted_canary_and_skips_private() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("day1")).unwrap();
    fs::create_dir_all(tmp.path().join("private")).unwrap();
    fs::write(
        tmp.path().join("day1/events.json"),
        format!("{{\"title\":\"Call with {}\"}}\n", CANARY.to_uppercase()),
    )
    .unwrap();
    fs::write(tmp.path().join("private/raw.json"), CANARY).unwrap();

    let hits = scan_tree(tmp.path(), &committed_denylist());
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(hits[0].starts_with("day1/events.json:1"), "{hits:?}");
}

#[test]
fn committed_fixtures_contain_no_denylisted_phrase() {
    let hits = scan_tree(&repo_fixtures(), &committed_denylist());
    assert!(
        hits.is_empty(),
        "denylisted phrases in committed fixtures:\n{}",
        hits.join("\n")
    );
}
