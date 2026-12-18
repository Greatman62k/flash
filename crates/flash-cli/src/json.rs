//! Machine-readable CLI output helpers.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Value, json};

/// Write one compact JSON line to stdout. Returns `Ok(false)` after the reader
/// closes the pipe so callers can stop quietly.
pub(crate) fn write_line(value: &Value) -> Result<bool> {
    let mut stdout = io::stdout().lock();
    let encoded = serde_json::to_string(value).context("encode JSON output")?;
    match stdout
        .write_all(encoded.as_bytes())
        .and_then(|()| stdout.write_all(b"\n"))
    {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(error) => Err(error).context("write JSON output"),
    }
}

/// Emit a command error, as JSON when requested.
pub(crate) fn emit_error(json_output: bool, error: &anyhow::Error) -> u8 {
    if !json_output {
        eprintln!("flash: {error}");
        return 1;
    }
    let value = json!({
        "version": 1,
        "ok": false,
        "error": error.to_string(),
    });
    match write_line(&value) {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(write_error) => {
            eprintln!("flash: {write_error}");
            1
        }
    }
}

/// Encode one path. Valid UTF-8 stays a string; raw non-UTF-8 bytes also carry
/// a lossy display string and a hex form.
pub(crate) fn path_value(path: &Path) -> Value {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bytes = path.as_os_str().as_bytes();
        match std::str::from_utf8(bytes) {
            Ok(text) => Value::String(text.to_string()),
            Err(_) => json!({
                "lossy": String::from_utf8_lossy(bytes),
                "hex": hex(bytes),
            }),
        }
    }
    #[cfg(not(unix))]
    {
        Value::String(path.to_string_lossy().into_owned())
    }
}

pub(crate) fn paths_value(paths: &[PathBuf]) -> Value {
    Value::Array(paths.iter().map(|path| path_value(path)).collect())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_path_is_a_json_string() {
        assert_eq!(path_value(Path::new("/tmp/repo")), json!("/tmp/repo"));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_path_keeps_hex_bytes() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let path = PathBuf::from(OsString::from_vec(b"/tmp/bad-\xff".to_vec()));
        let value = path_value(&path);
        assert_eq!(value["hex"], json!("2f746d702f6261642dff"));
        assert!(
            value["lossy"]
                .as_str()
                .is_some_and(|text| text.contains("bad"))
        );
    }
}
