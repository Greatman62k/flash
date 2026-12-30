//! Background copies of project snapshots to a configured keeper.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use flash_engine::ObjectId;
use flash_keeper::Client;

use crate::project;

const ENDPOINT_FILE: &str = "KEEPER";
const STATUS_FILE: &str = "KEEPER_STATUS";
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CopyRecord {
    pub snapshot: Option<ObjectId>,
    pub copied_at_ms: Option<u64>,
    pub(super) endpoint: Option<String>,
    pub(super) keeper_uid: Option<u32>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Health {
    pub configured: bool,
    pub config_error: Option<String>,
    pub record: CopyRecord,
    pub status_error: Option<String>,
    pub connection_error: Option<String>,
    pub behind: bool,
    pub redirected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub socket: PathBuf,
    pub keeper_uid: u32,
}

pub(crate) fn configure(vault_root: &Path, socket: &Path, keeper_uid: u32) -> Result<()> {
    if !socket.is_absolute() {
        bail!(
            "keeper socket must be an absolute path: {}",
            socket.display()
        );
    }
    if socket.as_os_str().is_empty() {
        bail!("keeper socket path is empty");
    }
    let encoded = hex_encode(project::path_bytes(socket));
    let contents = format!("flash-keeper-v2\n{keeper_uid}\n{encoded}\n");
    project::write_private_atomic(&vault_root.join(ENDPOINT_FILE), contents.as_bytes())
        .context("save keeper connection for automatic copies")
}

pub(crate) fn endpoint(vault_root: &Path) -> Result<Option<Endpoint>> {
    let path = vault_root.join(ENDPOINT_FILE);
    let bytes = match read_private_control(&path, 32 * 1024) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let text = std::str::from_utf8(&bytes).context("keeper connection is not UTF-8 metadata")?;
    let mut lines = text.lines();
    if lines.next() != Some("flash-keeper-v2") {
        bail!("keeper connection has an unsupported format");
    }
    let keeper_uid = lines
        .next()
        .context("keeper connection has no keeper uid")?
        .parse::<u32>()
        .context("keeper connection has an invalid keeper uid")?;
    let encoded = lines
        .next()
        .context("keeper connection has no socket path")?;
    if lines.next().is_some() {
        bail!("keeper connection has extra data");
    }
    let socket = PathBuf::from(path_from_bytes(&hex_decode(encoded)?));
    if !socket.is_absolute() || socket.as_os_str().is_empty() {
        bail!("keeper connection does not contain an absolute socket path");
    }
    Ok(Some(Endpoint { socket, keeper_uid }))
}

pub(crate) fn health(vault_root: &Path, newest: Option<ObjectId>) -> Health {
    let (socket, config_error) = match endpoint(vault_root) {
        Ok(socket) => (socket, None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    let (record, status_error) = match read_record(vault_root) {
        Ok(record) => (record, None),
        Err(error) => (CopyRecord::default(), Some(format!("{error:#}"))),
    };
    let configured = socket.is_some();
    let connection_error = socket.as_ref().and_then(|endpoint| {
        Client::connect(&endpoint.socket, endpoint.keeper_uid, false)
            .err()
            .map(|error| format!("{error:#}"))
    });
    let behind = newest.is_some() && newest != record.snapshot;
    let redirected = socket.as_ref().is_some_and(|endpoint| {
        record.endpoint.as_deref().is_some_and(|last| {
            last != hex_encode(project::path_bytes(&endpoint.socket))
                || record.keeper_uid != Some(endpoint.keeper_uid)
        })
    });
    Health {
        configured,
        config_error,
        record,
        status_error,
        connection_error,
        behind,
        redirected,
    }
}

pub(super) fn read_record(vault_root: &Path) -> Result<CopyRecord> {
    let path = vault_root.join(STATUS_FILE);
    let bytes = match read_private_control(&path, 64 * 1024) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(CopyRecord::default());
        }
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).context("parse keeper copy status")?;
    let snapshot = value
        .get("snapshot")
        .and_then(serde_json::Value::as_str)
        .map(ObjectId::from_hex)
        .transpose()
        .context("read snapshot id in keeper copy status")?;
    let copied_at_ms = value
        .get("copied_at_ms")
        .and_then(serde_json::Value::as_u64);
    let endpoint = value
        .get("endpoint")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let keeper_uid = value
        .get("keeper_uid")
        .and_then(serde_json::Value::as_u64)
        .and_then(|uid| u32::try_from(uid).ok());
    let error = value
        .get("error")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    Ok(CopyRecord {
        snapshot,
        copied_at_ms,
        endpoint,
        keeper_uid,
        error,
    })
}

pub(super) fn write_record(vault_root: &Path, record: &CopyRecord) -> Result<()> {
    let value = serde_json::json!({
        "version": 1,
        "snapshot": record.snapshot.map(|id| id.to_hex()),
        "copied_at_ms": record.copied_at_ms,
        "endpoint": record.endpoint,
        "keeper_uid": record.keeper_uid,
        "error": record.error,
    });
    let bytes = serde_json::to_vec(&value).context("encode keeper copy status")?;
    project::write_private_atomic(&vault_root.join(STATUS_FILE), &bytes)
        .context("save keeper copy status")
}

pub(crate) fn note_success(
    vault_root: &Path,
    snapshot: ObjectId,
    socket: &Path,
    keeper_uid: u32,
) -> Result<()> {
    write_record(
        vault_root,
        &CopyRecord {
            snapshot: Some(snapshot),
            copied_at_ms: Some(current_ms()),
            endpoint: Some(hex_encode(project::path_bytes(socket))),
            keeper_uid: Some(keeper_uid),
            error: None,
        },
    )
}

pub(super) fn note_failure(vault_root: &Path, error: &str) {
    let mut record = match read_record(vault_root) {
        Ok(record) => record,
        Err(read_error) => CopyRecord {
            error: Some(format!("keeper status could not be read: {read_error:#}")),
            ..CopyRecord::default()
        },
    };
    record.error = Some(error.to_owned());
    let _ = write_record(vault_root, &record);
}

fn read_private_control(path: &Path, max_len: u64) -> std::io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() || metadata.len() > max_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "keeper metadata is not a regular file or is too large",
        ));
    }
    fs::read(path)
}

fn current_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub(super) fn hex_encode(bytes: Vec<u8>) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn hex_decode(text: &str) -> Result<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        bail!("keeper socket path has invalid hexadecimal data");
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for pair in pairs {
        let pair = std::str::from_utf8(pair).context("keeper socket path has invalid encoding")?;
        out.push(
            u8::from_str_radix(pair, 16)
                .context("keeper socket path has invalid hexadecimal data")?,
        );
    }
    Ok(out)
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;

    std::ffi::OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> std::ffi::OsString {
    String::from_utf8_lossy(bytes).into_owned().into()
}
