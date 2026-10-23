use clap::Parser;

/// WorkLens command-line tools.
#[derive(Debug, Parser)]
#[command(name = "worklens", version, about)]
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
}

fn main() {
    match Cli::parse().command {
        Some(Command::DenylistHash { phrase }) => {
            println!("{}", worklens_core::leak::entry_for(&phrase.join(" ")));
        }
        None => {}
    }
}
