#![forbid(unsafe_code)]

//! Flash CLI and Git guard entry points.

use std::ffi::{OsStr, OsString};
use std::path::Path;

pub mod agent_hooks;
mod agent_mark;
mod agent_process;
mod alerts;
mod backfill;
mod bypass;
pub mod commands;
mod confirm;
pub mod enrolled;
mod enrolled_marks;
pub mod events;
mod external_git;
pub mod guard;
mod home_files;
mod identity;
mod json;
mod keeper_sync;
mod notify;
mod output;
pub mod pair;
mod progress_line;
pub mod project;
pub mod service;
pub mod setup;
mod shell_probe;
mod shim;
mod syslog;
pub mod time;
pub mod trust;
pub mod uninstall;
mod user_file;

/// The role the current process was launched as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Normal `flash` command-line interface.
    Cli,
    /// The process was invoked through a `git` name, so it must guard Git.
    Guard,
    /// The process was invoked through a Flash `rm`/`mv` run shim.
    ShellShim,
}

/// Select the role from `argv[0]`.
///
/// The comparison uses the file stem as an `OsStr` so non-UTF-8 paths never
/// need to be converted to text.
pub fn role_from_argv0(argv0: &OsStr) -> Role {
    let stem = Path::new(argv0).file_stem();
    if stem == Some(OsStr::new("git")) {
        Role::Guard
    } else if stem == Some(OsStr::new("rm")) || stem == Some(OsStr::new("mv")) {
        Role::ShellShim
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
        args.push(OsString::from("flash"));
    }

    let argv0 = args
        .first()
        .map_or(OsStr::new("flash"), OsString::as_os_str);

    let label = args
        .iter()
        .skip(1)
        .take(2)
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let role = role_from_argv0(argv0);
    let perf = flash_engine::perf::span("process.total");
    let code = match role {
        Role::Guard => guard::run(args),
        Role::ShellShim => shim::run(args),
        Role::Cli => commands::run(args),
    };
    drop(perf);
    flash_engine::perf::flush(&format!("{role:?} {label}"));
    code
}
