//! Command-line interface for `flash`.

use std::ffi::OsString;

use clap::{Parser, Subcommand};

pub mod daemon;
pub mod doctor;
pub mod off;
pub mod on;
pub mod setup;
pub mod status;
pub mod undo;

/// Instant undo for your whole workspace.
#[derive(Debug, Parser)]
#[command(
    name = "flash",
    version,
    about = "Instant undo for your whole workspace",
    arg_required_else_help = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

/// Commands available in this build.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Set up the Git wrapper and shell hooks.
    Setup,

    /// Start protecting this project.
    On,

    /// Stop protecting this project.
    Off,

    /// Return to the state before the last guarded command.
    Undo {
        /// Confirm without an interactive terminal.
        #[arg(long)]
        yes: bool,
    },

    /// Show protection health, lag, and disk use.
    Status,

    /// Diagnose wrapper, service, watch limits, and disk.
    Doctor,

    /// Run the background watcher daemon.
    Daemon,
}

/// Parse and execute the CLI, returning a process exit code.
pub fn run(args: Vec<OsString>) -> u8 {
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            if let Err(print_error) = error.print() {
                eprintln!("flash: failed to print command-line error: {print_error}");
                return 1;
            }
            return u8::try_from(code).unwrap_or(1);
        }
    };

    match cli.command {
        Command::Setup => setup::run(),
        Command::On => on::run(),
        Command::Off => off::run(),
        Command::Undo { yes } => undo::run(yes),
        Command::Status => status::run(),
        Command::Doctor => doctor::run(),
        Command::Daemon => daemon::run(),
    }
}
