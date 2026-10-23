use clap::Parser;

/// WorkLens command-line tools.
#[derive(Debug, Parser)]
#[command(name = "worklens", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, clap::Subcommand)]
enum Command {}

fn main() {
    let _cli = Cli::parse();
}
