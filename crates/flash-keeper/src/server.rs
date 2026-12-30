//! Serve one protected user, one connection at a time.

use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::peer;
use crate::store::Store;
use crate::wire;

/// A silent client is dropped, so it cannot hold the keeper for good.
const IDLE: Duration = Duration::from_secs(30);

/// Bind `path`, replacing a socket that nothing answers. Anyone may connect;
/// who is served is decided by the caller's user id.
pub fn listen(path: &Path) -> Result<UnixListener> {
    if let Ok(found) = std::fs::symlink_metadata(path) {
        if !found.file_type().is_socket() || UnixStream::connect(path).is_ok() {
            bail!("{} is in use; choose another socket path", path.display());
        }
        std::fs::remove_file(path).context("remove stale socket")?;
    }
    let listener =
        UnixListener::bind(path).with_context(|| format!("listen on {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))
        .context("open the socket to callers")?;
    Ok(listener)
}

/// Answer `allowed_uid` until the listener fails.
pub fn serve(listener: &UnixListener, store: &mut Store, allowed_uid: u32) -> Result<()> {
    for stream in listener.incoming() {
        let stream = stream.context("accept a connection")?;
        if let Err(error) = converse(stream, store, allowed_uid) {
            eprintln!("flash keeper: {error:#}");
        }
    }
    Ok(())
}

fn converse(stream: UnixStream, store: &mut Store, allowed_uid: u32) -> Result<()> {
    stream.set_read_timeout(Some(IDLE))?;
    stream.set_write_timeout(Some(IDLE))?;
    let caller = peer::uid(&stream)?;
    if caller != allowed_uid {
        turn_away(&stream)?;
        bail!("refused a connection from user {caller}");
    }
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        let op = match wire::read_u8(&mut reader) {
            Ok(op) => op,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        answer(op, &mut reader, &mut writer, store)?;
        writer.flush()?;
    }
}

/// Say why before closing. One short read lets the caller's request arrive, so
/// it sees the reply and not a broken pipe.
fn turn_away(mut stream: &UnixStream) -> Result<()> {
    let why = anyhow::anyhow!("this keeper does not serve your user");
    wire::write_reply(&mut stream, Err(why))?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    let _ = stream.read(&mut [0; 64]);
    Ok(())
}

fn answer(op: u8, from: &mut impl Read, to: &mut impl Write, store: &mut Store) -> Result<()> {
    let reply = match op {
        wire::HAS => {
            let kind = wire::read_kind(from)?;
            Ok(vec![u8::from(store.has(kind, wire::read_id(from)?))])
        }
        wire::PUT => {
            let kind = wire::read_kind(from)?;
            let id = wire::read_id(from)?;
            let len = wire::read_u64(from)?;
            store.put(kind, id, len, from).map(|()| Vec::new())
        }
        wire::RECORD => {
            let id = wire::read_id(from)?;
            let project = wire::read_bytes(from)?;
            store.record(id, &project).map(|()| Vec::new())
        }
        wire::LIST => store.list().and_then(|lines| {
            let mut payload = Vec::new();
            wire::write_bytes(&mut payload, &lines)?;
            Ok(payload)
        }),
        wire::GET => return send(from, to, store),
        other => bail!("unknown request {other}"),
    };
    wire::write_reply(to, reply)?;
    Ok(())
}

fn send(from: &mut impl Read, to: &mut impl Write, store: &Store) -> Result<()> {
    let kind = wire::read_kind(from)?;
    match store.object(kind, wire::read_id(from)?) {
        Ok((mut file, len)) => {
            wire::write_reply(to, Ok(len.to_be_bytes().to_vec()))?;
            io::copy(&mut file, to)?;
        }
        Err(error) => wire::write_reply(to, Err(error))?,
    }
    Ok(())
}
