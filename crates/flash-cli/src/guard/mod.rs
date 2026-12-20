//! Git guard entry point.

mod aliases;
mod branch;
pub mod classify;
mod config;
pub(crate) mod hint;
pub(crate) mod linked_worktree;
mod locks;
mod options;
mod rules;
pub mod run;

pub(crate) use config::sanitize_git_probe;
pub use run::run;
