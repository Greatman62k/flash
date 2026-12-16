//! Git shim entry point.
//!
//! The shim will eventually classify and guard Git commands. Until then it
//! refuses to pass through so a mistaken installation cannot silently bypass
//! the protection path.

use std::ffi::OsString;

/// Run the shim role.
pub fn run(_args: Vec<OsString>) -> u8 {
    eprintln!("trail: git shim is not implemented in this build; invoke the real Git directly");
    1
}
