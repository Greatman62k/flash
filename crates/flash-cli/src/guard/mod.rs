//! Git guard entry point.

mod aliases;
mod branch;
pub mod classify;
mod config;
pub(crate) mod hint;
mod locks;
mod options;
mod rules;
pub mod run;

pub use run::run;
