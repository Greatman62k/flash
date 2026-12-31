//! Command-line interface for `flash`.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Parser, Subcommand};

pub mod agent_instructions;
pub mod allow_once;
mod changes;
pub mod checkpoint;
pub mod daemon;
pub mod doctor;
pub mod home;
pub mod hook;
mod keeper;
pub mod limit;
pub mod log;
mod lost_repository;
mod not_protected;
pub mod off;
pub mod on;
mod prompt;
pub mod restore;
mod restore_note;
pub mod run;
pub mod setup;
mod snapshot_id;
pub mod status;
mod status_headline;
pub mod undo;
mod undo_pair;
mod undo_removals;
mod undo_skip;
mod undo_snapshot;
mod undo_warn;
pub mod uninstall;

/// Instant undo for your whole workspace.
#[derive(Debug, Parser)]
#[command(
    name = "flash",
    version,
    about = "Instant undo for your whole workspace",
    arg_required_else_help = true,
    flatten_help = true,
    after_help = "For full details on one command, run `flash <command> --help` or `flash help <command>`.\n\nExamples:\n  flash setup --system\n  flash setup --no-service --system-home\n  flash uninstall --purge --binary\n  flash restore <id> --to DIR\n  flash undo --force"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

/// Commands available in this build.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Set up the Git wrapper, shell hooks, run shims, home registration and background service.
    Setup {
        /// Install only a system-wide /usr/local/bin/git wrapper (needs write access; run with sudo).
        #[arg(long)]
        system: bool,
        /// Do not install or start a background watcher service.
        #[arg(long, conflicts_with = "system")]
        no_service: bool,
        /// Also pin this Flash home in /etc/flash/HOME for container users without passwd entries (requires root).
        #[arg(long, requires = "no_service", conflicts_with = "system")]
        system_home: bool,
    },

    /// Run a command with Flash's wrapper, run shims, BASH_ENV and registered home active.
    Run {
        /// Command and arguments to run; use -- before a command that starts with '-'.
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<OsString>,
    },

    /// Start protecting this project and save the first snapshot.
    On,

    /// Stop protecting this project; guarded commands pass through.
    Off,

    /// Save a verified checkpoint of this project now.
    Checkpoint,

    /// List or restore the files copied from your home folder, outside any project.
    Home {
        #[command(subcommand)]
        action: Option<home::HomeAction>,
    },

    /// List snapshots, or versions of one path, newest first.
    Log {
        /// Optional path filter.
        path: Option<PathBuf>,
        /// Print one JSON object per line.
        #[arg(long)]
        json: bool,
    },

    /// Keep a second copy of snapshots that your user cannot delete.
    Keeper {
        #[command(subcommand)]
        action: keeper::KeeperAction,
    },

    /// List what was deleted, moved, cut or had its permissions changed since a snapshot.
    Changes {
        /// Snapshot id (8 or more characters) or Unix/UTC time to compare from.
        #[arg(long, value_name = "ID_OR_TIME")]
        since: String,
        /// Also print the removed lines. They may include secrets.
        #[arg(long)]
        lines: bool,
        /// Print one JSON object per path.
        #[arg(long)]
        json: bool,
    },

    /// Restore a snapshot by id or --at time, in place or into --to DIR.
    Restore {
        /// Snapshot id (8 or more characters), or workspace-relative paths when --at is used.
        #[arg(value_name = "ID_OR_PATH")]
        targets: Vec<OsString>,
        /// Restore the newest snapshot at or before this time (Unix seconds/ms or UTC date/time).
        #[arg(long, value_name = "TIME")]
        at: Option<String>,
        /// Restore into a new or empty directory instead of in place.
        #[arg(long)]
        to: Option<PathBuf>,
        /// Restore into the project (the default when --to is omitted).
        #[arg(long)]
        in_place: bool,
        /// Remove files not in the snapshot (in-place restore only).
        #[arg(long)]
        exact: bool,
        /// Confirm without an interactive terminal (required with --json for in-place restore).
        #[arg(long)]
        yes: bool,
        /// Print one JSON result object.
        #[arg(long)]
        json: bool,
    },

    /// Return to the state before the last guarded command (exact restore).
    Undo {
        /// Confirm without an interactive terminal (required with --json). Removing a branch
        /// or unlinking a worktree still asks a person at a terminal.
        #[arg(long)]
        yes: bool,
        /// Print one JSON result object.
        #[arg(long)]
        json: bool,
        /// Restore even if protection was switched off after that snapshot.
        #[arg(long)]
        force: bool,
    },

    /// Show protection health, last check age, capture lag, disk use and skipped files.
    Status {
        /// Print one JSON status object.
        #[arg(long)]
        json: bool,
    },

    /// Diagnose wrapper, shell probes, service, home registration, watch limits, disk and current project.
    Doctor {
        /// Print one JSON report object.
        #[arg(long)]
        json: bool,
    },

    /// Show, set or remove this project's vault size limit (`flash limit 20GiB`).
    Limit {
        /// Largest vault size: a whole number of bytes, or a number with KiB, MiB, GiB or TiB.
        #[arg(value_name = "SIZE", conflicts_with = "remove")]
        size: Option<String>,
        /// Remove the limit.
        #[arg(long)]
        remove: bool,
    },

    /// Run the background watcher daemon (normally started by the service).
    Daemon,

    /// Checkpoint a Git command reported by an agent's pre-command hook.
    Hook {
        /// Agent name recorded by the installed hook (for example claude, codex, opencode).
        #[arg(long)]
        agent: Option<String>,
        /// Command string to inspect instead of reading a JSON tool call on stdin.
        #[arg(long)]
        command: Option<String>,
        /// Working directory for the command (defaults to the hook payload or current directory).
        #[arg(long)]
        cwd: Option<PathBuf>,
    },

    /// Let the next blocked guarded Git command run once (interactive terminal only).
    AllowOnce,

    /// Print Markdown instructions to paste into AGENTS.md or CLAUDE.md.
    AgentInstructions,

    /// Stop protection and remove the wrapper, shell hooks, run shims, home registration and service.
    Uninstall {
        /// Remove only the system-wide /usr/local/bin/git wrapper (run with sudo).
        #[arg(long, conflicts_with_all = ["system_home", "purge", "binary"])]
        system: bool,
        /// Also remove the system Flash home pin in /etc/flash/HOME (run with sudo).
        #[arg(long, conflicts_with = "system")]
        system_home: bool,
        /// Also delete all Flash snapshots and history from the Flash home.
        #[arg(long, conflicts_with = "system")]
        purge: bool,
        /// Confirm --purge without prompting (still requires a terminal).
        #[arg(long, requires = "purge")]
        yes: bool,
        /// Also remove the Flash executable (uses `cargo uninstall flash-cli` when cargo installed it).
        #[arg(long)]
        binary: bool,
    },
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
        Command::Setup {
            system,
            no_service,
            system_home,
        } => setup::run(system, no_service, system_home),
        Command::Run { command } => run::run(&command),
        Command::On => on::run(),
        Command::Off => off::run(),
        Command::Checkpoint => checkpoint::run(),
        Command::Home { action } => home::run(action),
        Command::Log { path, json } => log::run(path.as_deref(), json),
        Command::Keeper { action } => keeper::run(&action),
        Command::Changes { since, lines, json } => changes::run(&since, lines, json),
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
        Command::Undo { yes, json, force } => undo::run(yes, json, force),
        Command::Status { json } => status::run(json),
        Command::Doctor { json } => doctor::run(json),
        Command::Limit { size, remove } => limit::run(size.as_deref(), remove),
        Command::Daemon => daemon::run(),
        Command::Hook {
            agent,
            command,
            cwd,
        } => hook::run(agent, command, cwd),
        Command::AllowOnce => allow_once::run(),
        Command::AgentInstructions => agent_instructions::run(),
        Command::Uninstall {
            system,
            system_home,
            purge,
            yes,
            binary,
        } => uninstall::run(system, system_home, purge, yes, binary),
    }
}
