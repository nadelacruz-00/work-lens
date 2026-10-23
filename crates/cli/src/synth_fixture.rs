//! `worklens synth-fixture`: write a deterministic synthetic fixture day.

use crate::import_v1::Failure;
use clap::Args;
use std::path::PathBuf;
use worklens_core::fixtures::FixtureDay;
use worklens_core::fixtures::synth;

#[derive(Debug, Args)]
pub struct SynthFixture {
    /// Seed; the same seed and day always give the same file.
    #[arg(long)]
    seed: u64,
    /// Local calendar day, `YYYY-MM-DD`.
    #[arg(long)]
    day: String,
    /// Minutes east of UTC for the day's local working hours.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    tz_offset_minutes: i32,
    /// Write a day with zero events and tasks.
    #[arg(long)]
    empty: bool,
    /// Make one task and one event title a prompt-injection probe.
    #[arg(long, conflicts_with = "empty")]
    injected_title: bool,
    /// Fixture day whose tasks become this day's `yesterdayRef`.
    #[arg(long)]
    yesterday_from: Option<PathBuf>,
    /// Output fixture file.
    #[arg(long)]
    out: PathBuf,
}

fn fail(message: impl std::fmt::Display) -> Failure {
    Failure {
        code: 1,
        message: message.to_string(),
    }
}

pub fn run(args: SynthFixture) -> Result<(), Failure> {
    let day = synth::parse_day(&args.day).map_err(|e| Failure {
        code: 2,
        message: e,
    })?;
    let mut fixture = if args.empty {
        synth::empty_day(args.seed, day, args.tz_offset_minutes)
    } else {
        let mut d = synth::v1_like_day(args.seed, day, args.tz_offset_minutes);
        synth::enrich(&mut d, args.seed);
        d
    };
    if args.injected_title {
        synth::inject_title(&mut fixture);
    }
    if let Some(path) = &args.yesterday_from {
        let bytes = std::fs::read(path).map_err(|e| fail(format!("{}: {e}", path.display())))?;
        let prev: FixtureDay =
            serde_json::from_slice(&bytes).map_err(|e| fail(format!("{}: {e}", path.display())))?;
        fixture.yesterday_ref = Some(synth::yesterday_ref(&prev));
    }
    let mut json = serde_json::to_string_pretty(&fixture).map_err(fail)?;
    json.push('\n');
    if let Some(parent) = args.out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| fail(format!("{}: {e}", parent.display())))?;
    }
    std::fs::write(&args.out, json).map_err(|e| fail(format!("{}: {e}", args.out.display())))
}
