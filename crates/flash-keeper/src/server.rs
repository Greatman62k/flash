//! Serve a small bounded set of keeper clients in parallel.

use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::peer;
use crate::store::Store;
use crate::wire;
use anyhow::{Context, Result, bail};

const CONNECTION_LIMIT: usize = 4;
const REQUEST_BASE: Duration = Duration::from_secs(3);
const MIN_BYTES_PER_SECOND: u64 = 1 << 20;
const MAX_PROJECT_BYTES: u64 = 4096;
const RETENTION_CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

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

/// Answer `allowed_uid` while limiting concurrent connections and upload work.
pub fn serve(listener: &UnixListener, store: Store, allowed_uid: u32) -> Result<()> {
    let store = Arc::new(Mutex::new(store));
    let active = Arc::new(AtomicUsize::new(0));
    start_retention_worker(Arc::clone(&store), Arc::clone(&active))?;
    for stream in listener.incoming() {
        let stream = stream.context("accept a connection")?;
        let Some(permit) = ConnectionPermit::acquire(Arc::clone(&active)) else {
            drop(stream);
            continue;
        };
        let store = Arc::clone(&store);
        let active = Arc::clone(&active);
        thread::Builder::new()
            .name("flash-keeper-client".to_string())
            .spawn(move || {
                let _permit = permit;
                if let Err(error) = converse(stream, &store, allowed_uid, &active) {
                    eprintln!("flash keeper: {error:#}");
                }
            })
            .context("start keeper connection worker")?;
    }
    Ok(())
}

fn start_retention_worker(store: Arc<Mutex<Store>>, active: Arc<AtomicUsize>) -> Result<()> {
    thread::Builder::new()
        .name("flash-keeper-retention".to_string())
        .spawn(move || {
            loop {
                thread::sleep(RETENTION_CHECK_INTERVAL);
                if let Err(error) = with_store(&store, |store| {
                    if active.load(Ordering::Acquire) == 0 {
                        store.prune_if_due()?;
                    }
                    Ok(())
                }) {
                    eprintln!("flash keeper: scheduled retention pass failed: {error:#}");
                }
            }
        })
        .context("start keeper retention worker")?;
    Ok(())
}

struct ConnectionPermit {
    active: Arc<AtomicUsize>,
}

impl ConnectionPermit {
    fn acquire(active: Arc<AtomicUsize>) -> Option<Self> {
        let mut count = active.load(Ordering::Acquire);
        loop {
            if count >= CONNECTION_LIMIT {
                return None;
            }
            match active.compare_exchange_weak(
                count,
                count + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self { active }),
                Err(actual) => count = actual,
            }
        }
    }
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

fn converse(
    stream: UnixStream,
    store: &Mutex<Store>,
    allowed_uid: u32,
    active: &AtomicUsize,
) -> Result<()> {
    let caller = peer::uid(&stream)?;
    if caller != allowed_uid {
        turn_away(&stream)?;
        bail!("refused a connection from user {caller}");
    }
    with_store(store, |store| {
        if active.load(Ordering::Acquire) == 1 {
            store.prune_if_due()?;
        }
        Ok(())
    })?;
    loop {
        let started = Instant::now();
        let mut io = DeadlineIo {
            stream: &stream,
            started,
            deadline: deadline(started, 0),
        };
        let op = match wire::read_u8(&mut io) {
            Ok(op) => op,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        answer(op, &mut io, store, active)?;
    }
}

fn answer(
    op: u8,
    io: &mut DeadlineIo<'_>,
    store: &Mutex<Store>,
    active: &AtomicUsize,
) -> Result<()> {
    match op {
        wire::HAS => {
            let kind = wire::read_kind(io)?;
            let id = wire::read_id(io)?;
            let found = with_store(store, |store| Ok(store.has(kind, id)))?;
            wire::write_reply(io, Ok(vec![u8::from(found)]))?;
        }
        wire::PUT => upload(io, store)?,
        wire::RECORD => record(io, store, active)?,
        wire::LIST => {
            let lines = with_store(store, |store| store.list())?;
            io.allow_size(lines.len() as u64);
            let mut payload = Vec::new();
            wire::write_bytes(&mut payload, &lines)?;
            wire::write_reply(io, Ok(payload))?;
        }
        wire::GET => send(io, store)?,
        other => bail!("unknown request {other}"),
    }
    Ok(())
}

fn upload(io: &mut DeadlineIo<'_>, store: &Mutex<Store>) -> Result<()> {
    let kind = wire::read_kind(io)?;
    let id = wire::read_id(io)?;
    let len = wire::read_u64(io)?;
    io.allow_size(len);
    let mut pending = match with_store(store, |store| store.begin_upload(kind, id, len)) {
        Ok(pending) => pending,
        Err(error) => {
            let mut body = io.take(len);
            io::copy(&mut body, &mut io::sink())?;
            wire::write_reply(io, Err(error))?;
            return Ok(());
        }
    };
    let mut body = io.take(len);
    let received = io::copy(&mut body, pending.file_mut())?;
    if received != len {
        bail!("the upload ended after {received} of {len} bytes");
    }
    if let Err(error) = pending.file_mut().sync_all().context("sync keeper upload") {
        wire::write_reply(io, Err(error))?;
        return Ok(());
    }
    let result = with_store(store, |store| store.finish_upload(pending)).map(|()| Vec::new());
    wire::write_reply(io, result)?;
    Ok(())
}

fn record(io: &mut DeadlineIo<'_>, store: &Mutex<Store>, active: &AtomicUsize) -> Result<()> {
    let id = wire::read_id(io)?;
    let len = wire::read_u64(io)?;
    if len > MAX_PROJECT_BYTES {
        bail!("the project path is too long");
    }
    io.allow_size(len);
    let mut project = vec![0; len as usize];
    io.read_exact(&mut project)?;
    with_store(store, |store| {
        store.record_from_client(id, &project, active.load(Ordering::Acquire) == 1)
    })?;
    wire::write_reply(io, Ok(Vec::new()))?;
    Ok(())
}

fn send(io: &mut DeadlineIo<'_>, store: &Mutex<Store>) -> Result<()> {
    let kind = wire::read_kind(io)?;
    let id = wire::read_id(io)?;
    let (mut file, len) = with_store(store, |store| store.object(kind, id))?;
    io.allow_size(len);
    wire::write_reply(io, Ok(len.to_be_bytes().to_vec()))?;
    let sent = io::copy(&mut file, io)?;
    if sent != len {
        bail!("the keeper sent {sent} of {len} bytes");
    }
    Ok(())
}

fn with_store<T>(store: &Mutex<Store>, action: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
    let mut store = store
        .lock()
        .map_err(|_| anyhow::anyhow!("keeper store lock was poisoned"))?;
    action(&mut store)
}

/// Say why before closing. One short read lets the caller's request arrive, so
/// it sees the reply and not a broken pipe.
fn turn_away(stream: &UnixStream) -> Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let why = anyhow::anyhow!("this keeper does not serve your user");
    let mut reply = stream.try_clone()?;
    wire::write_reply(&mut reply, Err(why))?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    let mut reader = stream.try_clone()?;
    let _ = reader.read(&mut [0; 64]);
    Ok(())
}

fn deadline(started: Instant, size: u64) -> Instant {
    let seconds = size.div_ceil(MIN_BYTES_PER_SECOND);
    let budget = REQUEST_BASE + Duration::from_secs(seconds);
    started.checked_add(budget).unwrap_or(started)
}

struct DeadlineIo<'a> {
    stream: &'a UnixStream,
    started: Instant,
    deadline: Instant,
}

impl DeadlineIo<'_> {
    fn allow_size(&mut self, size: u64) {
        self.deadline = deadline(self.started, size);
    }

    fn remaining(&self) -> io::Result<Duration> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "keeper request deadline expired",
            ))
        } else {
            Ok(remaining)
        }
    }
}

impl Read for DeadlineIo<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        let received = self.stream.read(buffer)?;
        if Instant::now() > self.deadline {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "keeper request deadline expired",
            ))
        } else {
            Ok(received)
        }
    }
}

impl Write for DeadlineIo<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        let sent = self.stream.write(buffer)?;
        if Instant::now() > self.deadline {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "keeper request deadline expired",
            ))
        } else {
            Ok(sent)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.remaining()?;
        self.stream.flush()
    }
}
