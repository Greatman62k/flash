//! Flashtrail library.
//!
//! The binary has two entry roles selected from `argv[0]`: the normal CLI and
//! the `git` shim. The daemon is a CLI subcommand so it can share the same
//! argument parser and error handling.

use std::ffi::{OsStr, OsString};
use std::path::Path;

pub mod cli;
pub mod config;
pub mod engine;
pub mod project;
pub mod service;
pub mod shim;
pub mod watch;

/// The role the current process was launched as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Normal `trail` command-line interface.
    Cli,
    /// The process was invoked through a `git` name, so it must guard Git.
    Shim,
}

/// Select the role from `argv[0]`.
///
/// The comparison uses the file stem as an `OsStr` so non-UTF-8 paths never
/// need to be converted to text.
pub fn role_from_argv0(argv0: &OsStr) -> Role {
    if Path::new(argv0).file_stem() == Some(OsStr::new("git")) {
        Role::Shim
    } else {
        Role::Cli
    }
}

/// Run the binary with already-collected arguments.
///
/// Returns a process exit code so `main` can stay tiny and tests can exercise
/// the same entry point without spawning a process.
pub fn run(mut args: Vec<OsString>) -> u8 {
    if args.is_empty() {
        args.push(OsString::from("trail"));
    }

    let role = match args.first() {
        Some(argv0) => role_from_argv0(argv0),
        None => Role::Cli,
    };

    match role {
        Role::Shim => shim::run(args),
        Role::Cli => cli::run(args),
    }
}
