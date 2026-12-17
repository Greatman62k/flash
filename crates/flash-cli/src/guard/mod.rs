//! Git guard entry point.
//!
//! The guard will eventually classify and block risky Git commands. Until
//! then it refuses to pass through so a mistaken installation cannot silently
//! bypass the protection path.

pub mod classify;

use std::ffi::OsString;

/// Run the guard role.
pub fn run(_args: Vec<OsString>) -> u8 {
    eprintln!("flash: git guard is not implemented in this build; invoke the real Git directly");
    1
}
