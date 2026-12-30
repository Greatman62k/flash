//! A separate local snapshot store, served over a Unix socket by another user.
//! The keeper applies its own retention policy; nothing leaves the machine.

#![forbid(unsafe_code)]

mod client;
mod peer;
mod server;
mod store;
mod wire;

pub use client::Client;
pub use server::{listen, serve};
pub use store::Store;
