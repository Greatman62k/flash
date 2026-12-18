//! Command-line interface for `flash`.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Parser, Subcommand};

pub mod agent_instructions;
pub mod allow_once;
pub mod checkpoint;
pub mod daemon;
pub mod doctor;
pub mod log;
pub mod off;
pub mod on;
mod prompt;
pub mod restore;
pub mod run;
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
    Setup {
        /// Install a system-wide Git wrapper in /usr/local/bin.
        #[arg(long)]
        system: bool,
    },

    /// Run a command with Flash's Git wrapper and shell environment active.
    Run {
        /// Command and arguments to run.
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<OsString>,
    },

    /// Start protecting this project.
    On,

    /// Stop protecting this project.
    Off,

    /// Save a checkpoint now.
    Checkpoint,

    /// List snapshots and file versions.
    Log {
        /// Optional path filter.
        path: Option<PathBuf>,
        /// Print one JSON object per line.
        #[arg(long)]
        json: bool,
    },

    /// Restore a snapshot by id or time.
    Restore {
        /// Snapshot id, or workspace-relative paths when --at is used.
        #[arg(value_name = "ID_OR_PATH")]
        targets: Vec<OsString>,
        /// Restore the newest snapshot at or before this time (Unix seconds/ms or UTC date).
        #[arg(long, value_name = "TIME")]
        at: Option<String>,
        /// Restore into a new or empty directory.
        #[arg(long)]
        to: Option<PathBuf>,
        /// Restore in place (the default when --to is omitted).
        #[arg(long)]
        in_place: bool,
        /// Remove files not in the snapshot when restoring in place.
        #[arg(long)]
        exact: bool,
        /// Confirm without an interactive terminal.
        #[arg(long)]
        yes: bool,
        /// Print one JSON object.
        #[arg(long)]
        json: bool,
    },

    /// Return to the state before the last guarded command.
    Undo {
        /// Confirm without an interactive terminal.
        #[arg(long)]
        yes: bool,
        /// Print one JSON object.
        #[arg(long)]
        json: bool,
    },

    /// Show protection health, lag, and disk use.
    Status {
        /// Print one JSON object.
        #[arg(long)]
        json: bool,
    },

    /// Diagnose wrapper, service, watch limits, and disk.
    Doctor {
        /// Print one JSON object.
        #[arg(long)]
        json: bool,
    },

    /// Run the background watcher daemon.
    Daemon,

    /// Allow the next blocked guarded Git command once.
    AllowOnce,

    /// Print Markdown instructions to paste into AGENTS.md or CLAUDE.md.
    AgentInstructions,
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
        Command::Setup { system } => setup::run(system),
        Command::Run { command } => run::run(&command),
        Command::On => on::run(),
        Command::Off => off::run(),
        Command::Checkpoint => checkpoint::run(),
        Command::Log { path, json } => log::run(path.as_deref(), json),
        Command::Restore {
            targets,
            at,
            to,
            in_place,
            exact,
            yes,
            json,
        } => restore::run(
            &targets,
            at.as_deref(),
            to.as_deref(),
            in_place,
            exact,
            yes,
            json,
        ),
        Command::Undo { yes, json } => undo::run(yes, json),
        Command::Status { json } => status::run(json),
        Command::Doctor { json } => doctor::run(json),
        Command::Daemon => daemon::run(),
        Command::AllowOnce => allow_once::run(),
        Command::AgentInstructions => agent_instructions::run(),
    }
}
