use clap::Parser;

#[cfg(unix)]
mod browser_host;
mod day;
#[cfg(target_os = "linux")]
mod doctor;
mod eod;
mod import_v1;
mod logs;
#[cfg(target_os = "linux")]
mod probe;
mod synth_fixture;

/// WorkLens command-line tools.
#[derive(Debug, Parser)]
#[command(name = "worklens", version, about, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Print the fixtures denylist line for a phrase (`sha256:<hex>`).
    DenylistHash {
        /// The phrase to hash; several words may be given unquoted.
        #[arg(required = true, num_args = 1..)]
        phrase: Vec<String>,
    },
    /// Export V1 sessions as a fixture day (raw into `fixtures/private/`, or anonymised).
    ImportV1(import_v1::ImportV1),
    /// Render a fixture day's end-of-day report (recorded or live model).
    Eod(eod::Eod),
    /// Check the extension, pair file, keystore, browser helper, socket and database.
    #[cfg(target_os = "linux")]
    Doctor(doctor::Doctor),
    /// Log tools: `logs stats` prints p50/p95/p99 per span name.
    Logs(logs::Logs),
    /// Print one day's events from a WorkLens database.
    Day(day::Day),
    /// Write a deterministic synthetic fixture day (seeded; no real data).
    SynthFixture(synth_fixture::SynthFixture),
    /// Native-messaging host started by the browser extension (Unix only).
    #[cfg(unix)]
    BrowserHost(browser_host::BrowserHost),
    /// Install, check or remove the browser native-messaging host (Unix only).
    #[cfg(unix)]
    BrowserHelper(browser_host::install::BrowserHelper),
    /// Manual live checks of a platform backend (GNOME, Linux only).
    #[cfg(target_os = "linux")]
    Probe(probe::Probe),
}

/// Drains the log writer, then exits: `process::exit` runs no destructors.
fn exit(code: i32) -> ! {
    worklens_core::telemetry::flush_logs();
    std::process::exit(code)
}

fn main() {
    match Cli::parse().command {
        Some(Command::DenylistHash { phrase }) => {
            match worklens_core::leak::entry_for(&phrase.join(" ")) {
                Ok(line) => println!("{line}"),
                Err(err) => {
                    eprintln!("worklens: {err}");
                    exit(2);
                }
            }
        }
        Some(Command::ImportV1(args)) => {
            if let Err(f) = import_v1::run(args) {
                eprintln!("worklens: {}", f.message);
                exit(f.code);
            }
        }
        Some(Command::Eod(args)) => {
            if let Err(f) = eod::run(args) {
                eprintln!("worklens: {}", f.message);
                exit(f.code);
            }
        }
        Some(Command::Day(args)) => {
            if let Err(f) = day::run(args) {
                eprintln!("worklens: {}", f.message);
                exit(f.code);
            }
        }
        Some(Command::Logs(args)) => {
            if let Err(f) = logs::run(args) {
                eprintln!("worklens: {}", f.message);
                exit(f.code);
            }
        }
        #[cfg(target_os = "linux")]
        Some(Command::Doctor(args)) => {
            if let Err(f) = doctor::run(args) {
                eprintln!("worklens: {}", f.message);
                exit(f.code);
            }
        }
        Some(Command::SynthFixture(args)) => {
            if let Err(f) = synth_fixture::run(args) {
                eprintln!("worklens: {}", f.message);
                exit(f.code);
            }
        }
        #[cfg(unix)]
        Some(Command::BrowserHost(args)) => {
            // Stdout is the native-messaging channel: logs go to the file (or stderr), never stdout.
            worklens_core::telemetry::init_default_logging();
            if let Err(f) = browser_host::run(args) {
                eprintln!("worklens: {}", f.message);
                exit(f.code);
            }
        }
        #[cfg(unix)]
        Some(Command::BrowserHelper(args)) => {
            if let Err(f) = browser_host::install::run(args) {
                eprintln!("worklens: {}", f.message);
                exit(f.code);
            }
        }
        #[cfg(target_os = "linux")]
        Some(Command::Probe(args)) => {
            if let Err(f) = probe::run(args) {
                eprintln!("worklens: {}", f.message);
                exit(f.code);
            }
        }
        None => {}
    }
    worklens_core::telemetry::flush_logs();
}
