//! The `phineas` command-line tool.
//!
//! Exit codes: 0 on success, 1 when a command fails, 2 for a usage error.

mod scan;
mod threads;

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use phineas_core::Error;

type CommandResult = Result<(), Box<dyn std::error::Error>>;

#[derive(Debug, Parser)]
#[command(name = "phineas", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the model on prompts and record its MLP neurons
    Scan(scan::Args),
    /// Work out which neurons respond to what, from a scan (not implemented yet)
    Map,
    /// Switch neurons off and compare with random controls (not implemented yet)
    Ablate,
}

fn run(command: &Command) -> CommandResult {
    let feature = match command {
        Command::Scan(args) => return scan::run(args),
        Command::Map => "map",
        Command::Ablate => "ablate",
    };
    Err(Error::NotImplemented { feature }.into())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
