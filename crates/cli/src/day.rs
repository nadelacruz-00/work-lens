//! `worklens day`: print one day's timeline from a WorkLens database.

use crate::import_v1::Failure;
use clap::Args;
use std::path::PathBuf;
use worklens_core::events::{EventError, render_day};
use worklens_core::fixtures::synth::parse_day;
use worklens_core::store::Store;
use worklens_core::time::SystemClock;

#[derive(Debug, Args)]
pub struct Day {
    /// The WorkLens database file.
    #[arg(long)]
    db: PathBuf,
    /// Local calendar day, `YYYY-MM-DD` (default: today).
    #[arg(long)]
    date: Option<String>,
    /// Minutes east of UTC for the local day.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    tz_offset_minutes: i32,
}

pub fn run(args: Day) -> Result<(), Failure> {
    let date = args
        .date
        .as_deref()
        .map(parse_day)
        .transpose()
        .map_err(|message| Failure { code: 2, message })?;
    if !args.db.is_file() {
        return Err(Failure {
            code: 1,
            message: format!("{}: database not found", args.db.display()),
        });
    }
    let store = Store::open(&args.db).map_err(|e| Failure {
        code: 1,
        message: format!("{}: {e}", args.db.display()),
    })?;
    let text =
        render_day(&store, date, args.tz_offset_minutes, &SystemClock).map_err(|e| Failure {
            code: match e {
                EventError::Validation(_) => 2,
                EventError::Store(_) => 1,
            },
            message: e.to_string(),
        })?;
    print!("{text}");
    Ok(())
}
