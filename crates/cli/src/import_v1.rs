//! `worklens import-v1`: export V1 sessions as a fixture day.

use clap::Args;
use std::path::{Component, Path, PathBuf};
use worklens_core::anonymise::Anonymiser;
use worklens_core::import_v1::{open_v1, read_v1};

#[derive(Debug, Args)]
pub struct ImportV1 {
    /// V1 `worklens.db` (copied from the Windows machine).
    #[arg(long)]
    db: PathBuf,
    /// Session id to export; repeat for several sessions of the same day.
    #[arg(long = "session", required = true, num_args = 1..)]
    sessions: Vec<i64>,
    /// Output fixture file.
    #[arg(long)]
    out: PathBuf,
    /// Replace names, titles and URLs with fake words.
    #[arg(long)]
    anonymise: bool,
    /// Seed for the anonymiser (default 0).
    #[arg(long, requires = "anonymise")]
    seed: Option<u64>,
}

/// A failure with the process exit code to use.
#[derive(Debug)]
pub struct Failure {
    pub code: i32,
    pub message: String,
}

fn fail(code: i32, message: impl std::fmt::Display) -> Failure {
    Failure {
        code,
        message: message.to_string(),
    }
}

/// `path` made absolute with symlinks resolved as far as it exists; the
/// not-yet-existing tail is appended lexically (`..` resolved first).
fn resolved(path: &Path) -> std::io::Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    let mut lexical = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                lexical.pop();
            }
            Component::CurDir => {}
            other => lexical.push(other),
        }
    }
    let mut tail = Vec::new();
    let mut base = lexical.as_path();
    loop {
        match base.canonicalize() {
            Ok(mut real) => {
                real.extend(tail.iter().rev());
                return Ok(real);
            }
            Err(_) => match (base.parent(), base.file_name()) {
                (Some(parent), Some(name)) => {
                    tail.push(name.to_owned());
                    base = parent;
                }
                _ => return Ok(lexical),
            },
        }
    }
}

/// True when the output file's immediate parent directory, with symlinks
/// resolved, ends in the two components `fixtures/private`. An ancestor named
/// `private` elsewhere (macOS `/private/var/...`) does not count.
fn in_fixtures_private(out: &Path) -> std::io::Result<bool> {
    let full = resolved(out)?;
    let Some(parent) = full.parent() else {
        return Ok(false);
    };
    let mut last = parent.components().rev().map(|c| c.as_os_str());
    Ok(last.next().is_some_and(|c| c == "private") && last.next().is_some_and(|c| c == "fixtures"))
}

pub fn run(args: ImportV1) -> Result<(), Failure> {
    if !args.anonymise {
        let private = in_fixtures_private(&args.out).map_err(|e| fail(1, e))?;
        if !private {
            return Err(fail(
                2,
                format!(
                    "raw V1 exports hold client data and may only be written directly inside a `fixtures/private/` directory; \
                     refusing {}. Pass --anonymise to write a committable copy.",
                    args.out.display()
                ),
            ));
        }
    }
    let conn = open_v1(&args.db).map_err(|e| fail(1, format!("{}: {e}", args.db.display())))?;
    let mut day = read_v1(&conn, &args.sessions).map_err(|e| fail(1, e))?;
    if args.anonymise {
        day = Anonymiser::new(args.seed.unwrap_or(0)).day(&day);
    }
    let mut json = serde_json::to_string_pretty(&day).map_err(|e| fail(1, e))?;
    json.push('\n');
    if let Some(parent) = args.out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| fail(1, format!("{}: {e}", parent.display())))?;
    }
    std::fs::write(&args.out, json).map_err(|e| fail(1, format!("{}: {e}", args.out.display())))?;
    Ok(())
}
