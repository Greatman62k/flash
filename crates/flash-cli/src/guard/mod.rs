//! Git guard entry point.

mod aliases;
pub mod classify;
mod config;
mod locks;
mod options;
mod rules;
pub mod run;

pub use run::run;
