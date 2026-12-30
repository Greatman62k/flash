//! Who is at the other end of a socket, as told by the kernel.

use std::os::unix::net::UnixStream;

use anyhow::{Context, Result};

#[cfg(target_os = "linux")]
pub fn uid(stream: &UnixStream) -> Result<u32> {
    use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
    let peer = getsockopt(stream, PeerCredentials).context("read socket peer")?;
    Ok(peer.uid())
}

#[cfg(not(target_os = "linux"))]
pub fn uid(stream: &UnixStream) -> Result<u32> {
    let (uid, _) = nix::unistd::getpeereid(stream).context("read socket peer")?;
    Ok(uid.as_raw())
}
