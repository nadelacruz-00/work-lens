//! `worklens eod`: render a fixture day's end-of-day report (recorded or live model).

use crate::import_v1::Failure;
use clap::{ArgGroup, Args, ValueEnum};
use std::path::PathBuf;
use worklens_core::eod::pass2::{Pass2Input, parse_draft, run_pass2};
use worklens_core::eod::render::{ClientGroup, Format, render_client, render_personal};
use worklens_core::fixtures::FixtureDay;
use worklens_core::llm::{OpenRouterClient, RetryPolicy, TokioSleeper};
use worklens_core::secret::Secret;
use worklens_core::time::SystemClock;

const KEY_ENV: &str = "WORKLENS_OPENROUTER_KEY";

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Group {
    Status,
    Project,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Fmt {
    Md,
    Html,
    Text,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("source").required(true).args(["recorded", "live"])))]
pub struct Eod {
    /// Fixture day JSON.
    #[arg(long)]
    fixture: PathBuf,
    /// Raw model response (pass-2 JSON) to render instead of calling a model.
    #[arg(long)]
    recorded: Option<PathBuf>,
    /// Call the model live; the key comes from WORKLENS_OPENROUTER_KEY.
    #[arg(long, requires = "model")]
    live: bool,
    /// Model id for --live.
    #[arg(long)]
    model: Option<String>,
    /// Client report (the default).
    #[arg(long, conflicts_with = "personal")]
    client: bool,
    /// Personal view with time per project.
    #[arg(long)]
    personal: bool,
    /// Client grouping.
    #[arg(long, value_enum, default_value = "status")]
    group: Group,
    /// Output format.
    #[arg(long, value_enum, default_value = "md")]
    format: Fmt,
}

fn fail(code: i32, message: impl std::fmt::Display) -> Failure {
    Failure {
        code,
        message: message.to_string(),
    }
}

pub fn run(args: Eod) -> Result<(), Failure> {
    let text = std::fs::read_to_string(&args.fixture)
        .map_err(|e| fail(1, format!("{}: {e}", args.fixture.display())))?;
    let day: FixtureDay = serde_json::from_str(&text)
        .map_err(|e| fail(1, format!("{}: {e}", args.fixture.display())))?;
    let input = Pass2Input::from_fixture(&day).map_err(|e| fail(1, e))?;
    if input.has_nothing() {
        println!("Nothing recorded for {}.", input.day);
        return Ok(());
    }

    let draft = match &args.recorded {
        Some(path) => {
            let content = std::fs::read_to_string(path)
                .map_err(|e| fail(1, format!("{}: {e}", path.display())))?;
            parse_draft(&content, &input).map_err(|e| fail(1, e))?
        }
        None => live_draft(&args, &input)?,
    };

    let format = match args.format {
        Fmt::Md => Format::Markdown,
        Fmt::Html => Format::Html,
        Fmt::Text => Format::Text,
    };
    let out = if args.personal {
        render_personal(&draft, &input, format)
    } else {
        let group = match args.group {
            Group::Status => ClientGroup::ByStatus,
            Group::Project => ClientGroup::ByProject,
        };
        render_client(&draft, &input.projects, group, format)
    };
    println!("{out}");
    Ok(())
}

fn live_draft(
    args: &Eod,
    input: &Pass2Input,
) -> Result<worklens_core::eod::model::EodDraft, Failure> {
    let key = std::env::var(KEY_ENV)
        .ok()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| fail(2, format!("--live needs the API key in {KEY_ENV}")))?;
    let model = args
        .model
        .as_deref()
        .ok_or_else(|| fail(2, "--live needs --model"))?;
    let client = OpenRouterClient::with_default_base(Secret::new(key)).map_err(|e| fail(1, e))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| fail(1, e))?;
    let report = runtime.block_on(run_pass2(
        &client,
        &SystemClock,
        &TokioSleeper,
        &RetryPolicy::default(),
        input,
        model,
        &[],
    ));
    // Fixture days have no store, so the call records are not persisted.
    match report.result {
        Ok(Some((draft, _))) => Ok(draft),
        Ok(None) => Err(fail(1, "nothing to report")),
        Err(e) => Err(fail(1, e)),
    }
}
