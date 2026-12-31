//! Git guard entry point.

mod aliases;
mod ambient;
mod branch;
pub mod classify;
mod config;
pub(crate) mod hint;
pub(crate) mod hook;
pub(crate) mod linked_worktree;
mod locks;
mod options;
pub(crate) mod outside;
mod reach;
mod rules;
pub mod run;
pub(crate) mod worktree_add;

pub(crate) use config::sanitize_git_probe;
pub use run::run;
