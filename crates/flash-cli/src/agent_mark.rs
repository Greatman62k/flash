//! A mark that a detached process cannot shed.
//!
//! Linux has kept the "file locks" resource limit since 2.4 without applying
//! it. A process hands its limits to everything it starts, through `setsid`,
//! `env -i` and reparenting, and only root can raise one again. The hook lowers
//! the agent's, so whatever the agent starts from then on still shows it. Other
//! systems have no such limit, and rely on the processes above alone.

#[cfg(target_os = "linux")]
use rustix::process::{Pid, Resource, Rlimit, getrlimit, prlimit};

/// The limit's value in a marked process: "FLASH" in ASCII.
#[cfg(target_os = "linux")]
const MARK: u64 = 0x46_4C41_5348;

#[cfg(target_os = "linux")]
fn mark() -> u64 {
    // Tests use a lower value of their own, which can still be set when an
    // agent running them already carries the real one.
    #[cfg(feature = "test-seams")]
    if let Some(value) = std::env::var("FLASH_TEST_AGENT_MARK")
        .ok()
        .and_then(|value| value.parse().ok())
    {
        return value;
    }
    MARK
}

/// Mark the process `pid`, so that all it starts from now on carries it.
#[cfg(target_os = "linux")]
pub(crate) fn put(pid: u32) {
    let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
        return;
    };
    let value = Some(mark());
    let limit = Rlimit {
        current: value,
        maximum: value,
    };
    // Refused for another user's process, and where the limit is already lower.
    // The check of the processes above still stands then.
    let _ = prlimit(Some(pid), Resource::Locks, limit);
}

/// Whether this process was started by a marked one. Any process may lower the
/// limit again, so a lower value still counts. No limit at all is the default,
/// and only root can get back to it.
#[cfg(target_os = "linux")]
pub(crate) fn carried() -> bool {
    getrlimit(Resource::Locks)
        .maximum
        .is_some_and(|value| value <= mark())
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn put(_pid: u32) {}

#[cfg(not(target_os = "linux"))]
pub(crate) fn carried() -> bool {
    false
}
