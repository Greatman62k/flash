//! An add-only copy of snapshots, served over a Unix socket by another user.
//! Nothing leaves the machine. The protocol has no way to delete.

#![forbid(unsafe_code)]

mod client;
mod peer;
mod server;
mod store;
mod wire;

pub use client::Client;
pub use server::{listen, serve};
pub use store::Store;
