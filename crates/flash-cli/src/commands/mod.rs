//! Command-line interface for `flash`.

use std::ffi::OsString;

use clap::{Parser, Subcommand};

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
    /// Return to the state before the last guarded command.
    Undo {
        /// Confirm without an interactive terminal.
        #[arg(long)]
        yes: bool,
    },

    /// Run the background watcher daemon (reserved; not implemented yet).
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
        Command::Undo { yes } => undo::run(yes),
        Command::Daemon => {
            eprintln!("flash: daemon is not implemented in this build; do not start it yet");
            1
        }
    }
}
