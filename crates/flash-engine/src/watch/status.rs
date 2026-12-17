use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::vault::fs::write_atomic_path_unsynced;

/// Last reported watcher state, stored for `flash status`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WatcherStatus {
    pub pid: u32,
    pub updated_ms: u64,
    pub last_check_ms: u64,
    pub last_snapshot_ms: Option<u64>,
    pub last_capture_ms: Option<u64>,
    pub last_reconcile_ms: Option<u64>,
    pub last_reconcile_started_ms: Option<u64>,
    pub pending: bool,
    pub oldest_pending_ms: Option<u64>,
    pub last_event_ms: Option<u64>,
    pub degraded: bool,
    pub reconciling: bool,
    pub error: Option<String>,
    pub event_error: Option<String>,
    pub watch_error: Option<String>,
    pub tracked_files_error: Option<String>,
    pub status_error: Option<String>,
    pub skipped_files: Vec<PathBuf>,
}

impl WatcherStatus {
    /// Persist this status atomically in the vault.
    pub fn write(&self, vault_root: &Path) -> Result<()> {
        let mut text = String::from("flash-watcher 3\n");
        let _ = writeln!(&mut text, "pid={}", self.pid);
        let _ = writeln!(&mut text, "updated_ms={}", self.updated_ms);
        let _ = writeln!(&mut text, "last_check_ms={}", self.last_check_ms);
        write_optional_u64(&mut text, "last_snapshot_ms", self.last_snapshot_ms);
        write_optional_u64(&mut text, "last_capture_ms", self.last_capture_ms);
        write_optional_u64(&mut text, "last_reconcile_ms", self.last_reconcile_ms);
        write_optional_u64(
            &mut text,
            "last_reconcile_started_ms",
            self.last_reconcile_started_ms,
        );
        let _ = writeln!(&mut text, "pending={}", u8::from(self.pending));
        write_optional_u64(&mut text, "oldest_pending_ms", self.oldest_pending_ms);
        write_optional_u64(&mut text, "last_event_ms", self.last_event_ms);
        let _ = writeln!(&mut text, "degraded={}", u8::from(self.degraded));
        let _ = writeln!(&mut text, "reconciling={}", u8::from(self.reconciling));
        let _ = writeln!(
            &mut text,
            "error={}",
            single_line(self.error.as_deref().unwrap_or(""))
        );
        let _ = writeln!(
            &mut text,
            "event_error={}",
            single_line(self.event_error.as_deref().unwrap_or(""))
        );
        let _ = writeln!(
            &mut text,
            "watch_error={}",
            single_line(self.watch_error.as_deref().unwrap_or(""))
        );
        let _ = writeln!(
            &mut text,
            "tracked_files_error={}",
            single_line(self.tracked_files_error.as_deref().unwrap_or(""))
        );
        let _ = writeln!(
            &mut text,
            "status_error={}",
            single_line(self.status_error.as_deref().unwrap_or(""))
        );
        let mut skipped = self.skipped_files.clone();
        skipped.sort();
        for path in skipped {
            let _ = writeln!(&mut text, "skipped={}", hex_encode(&path_to_bytes(&path)));
        }
        write_atomic_path_unsynced(&vault_root.join("WATCHER"), text.as_bytes())
    }

    /// Read the status file, returning `None` when it does not exist.
    pub fn read(vault_root: &Path) -> Result<Option<Self>> {
        let path = vault_root.join("WATCHER");
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(Error::Io {
                    action: "read",
                    path,
                    source: error,
                });
            }
        };
        parse_status(&path, &contents).map(Some)
    }

    /// Whether the heartbeat is recent enough to trust.
    pub fn is_fresh(&self, now_ms: u64, max_age_ms: u64) -> bool {
        now_ms.saturating_sub(self.updated_ms) <= max_age_ms
    }

    /// Whether the watcher is fresh and has no known problem.
    pub fn is_protected(&self, now_ms: u64, max_age_ms: u64) -> bool {
        self.is_fresh(now_ms, max_age_ms)
            && !self.pending
            && self.last_reconcile_ms.is_some()
            && self
                .last_event_ms
                .zip(self.last_reconcile_ms)
                .is_none_or(|(event_ms, reconcile_ms)| event_ms <= reconcile_ms)
            && self.error.is_none()
            && self.event_error.is_none()
            && self.watch_error.is_none()
            && self.tracked_files_error.is_none()
            && self.status_error.is_none()
            && !self.degraded
            && !self.reconciling
    }
}

fn write_optional_u64(text: &mut String, key: &str, value: Option<u64>) {
    let _ = writeln!(
        text,
        "{key}={}",
        value.map(|value| value.to_string()).unwrap_or_default()
    );
}

fn single_line(value: &str) -> String {
    value.replace(['\n', '\r'], " ")
}

fn decode_path(status_path: &Path, value: &str) -> Result<PathBuf> {
    let bytes = hex_decode(value).ok_or_else(|| Error::InvalidWatcherStatus {
        path: status_path.to_path_buf(),
        reason: "invalid skipped path encoding",
    })?;
    path_from_bytes(&bytes).ok_or_else(|| Error::InvalidWatcherStatus {
        path: status_path.to_path_buf(),
        reason: "invalid skipped path bytes",
    })
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn hex_decode(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = hex_nibble(pair[0])?;
        let low = hex_nibble(pair[1])?;
        out.push((high << 4) | low);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(unix)]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Some(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    String::from_utf8(bytes.to_vec()).ok().map(PathBuf::from)
}

fn parse_optional_u64(status_path: &Path, key: &str, value: &str) -> Result<Option<u64>> {
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse::<u64>()
        .map(Some)
        .map_err(|_| Error::InvalidWatcherStatus {
            path: status_path.to_path_buf(),
            reason: match key {
                "last_snapshot_ms" => "invalid last_snapshot_ms",
                "last_capture_ms" => "invalid last_capture_ms",
                "last_reconcile_ms" => "invalid last_reconcile_ms",
                "last_reconcile_started_ms" => "invalid last_reconcile_started_ms",
                "oldest_pending_ms" => "invalid oldest_pending_ms",
                "last_event_ms" => "invalid last_event_ms",
                _ => "invalid numeric field",
            },
        })
}

fn parse_bool(status_path: &Path, value: &str) -> Result<bool> {
    match value {
        "0" | "false" => Ok(false),
        "1" | "true" => Ok(true),
        _ => Err(Error::InvalidWatcherStatus {
            path: status_path.to_path_buf(),
            reason: "invalid boolean field",
        }),
    }
}

fn parse_status(path: &Path, contents: &str) -> Result<WatcherStatus> {
    let mut lines = contents.lines();
    let header = lines.next();
    if !matches!(
        header,
        Some("flash-watcher 1" | "flash-watcher 2" | "flash-watcher 3")
    ) {
        return Err(Error::InvalidWatcherStatus {
            path: path.to_path_buf(),
            reason: "missing or unsupported header",
        });
    }
    let mut status = WatcherStatus::default();
    let mut pid = None;
    let mut updated_ms = None;
    let mut last_check_ms = None;
    for line in lines {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "pid" => pid = value.parse::<u32>().ok(),
            "updated_ms" => updated_ms = value.parse::<u64>().ok(),
            "last_check_ms" => last_check_ms = value.parse::<u64>().ok(),
            "last_snapshot_ms" => {
                status.last_snapshot_ms = parse_optional_u64(path, key, value)?;
            }
            "last_capture_ms" => {
                status.last_capture_ms = parse_optional_u64(path, key, value)?;
            }
            "last_reconcile_ms" => {
                status.last_reconcile_ms = parse_optional_u64(path, key, value)?;
            }
            "last_reconcile_started_ms" => {
                status.last_reconcile_started_ms = parse_optional_u64(path, key, value)?;
            }
            "pending" => status.pending = parse_bool(path, value)?,
            "oldest_pending_ms" => {
                status.oldest_pending_ms = parse_optional_u64(path, key, value)?;
            }
            "last_event_ms" => {
                status.last_event_ms = parse_optional_u64(path, key, value)?;
            }
            "degraded" => status.degraded = parse_bool(path, value)?,
            "reconciling" => status.reconciling = parse_bool(path, value)?,
            "error" if !value.is_empty() => status.error = Some(value.to_string()),
            "event_error" if !value.is_empty() => status.event_error = Some(value.to_string()),
            "watch_error" if !value.is_empty() => status.watch_error = Some(value.to_string()),
            "tracked_files_error" if !value.is_empty() => {
                status.tracked_files_error = Some(value.to_string());
            }
            "status_error" if !value.is_empty() => {
                status.status_error = Some(value.to_string());
            }
            "skipped" => status.skipped_files.push(decode_path(path, value)?),
            _ => {}
        }
    }
    let (Some(pid), Some(updated_ms), Some(last_check_ms)) = (pid, updated_ms, last_check_ms)
    else {
        return Err(Error::InvalidWatcherStatus {
            path: path.to_path_buf(),
            reason: "missing required fields",
        });
    };
    status.pid = pid;
    status.updated_ms = updated_ms;
    status.last_check_ms = last_check_ms;
    Ok(status)
}
