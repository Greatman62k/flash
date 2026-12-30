//! A record, kept outside the vault, that a project was enrolled.
//!
//! The vault is the only other evidence that Flash ever protected a project, so
//! once it is deleted "never enrolled" and "enrolled, then vanished" look the
//! same. The Git guard uses this record to tell them apart: a project that is
//! on record but has no vault is blocked instead of being enrolled again with
//! its earlier history gone.
//!
//! One file per project, `<home>/enrolled/<project-id-hex>`: the time in
//! milliseconds, a newline, then the workspace path. The same user can delete
//! it, as they can the vault; this is a tripwire, not a lock.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use flash_engine::ObjectId;

use crate::enrolled_marks;
use crate::project::{self, path_bytes};

/// Directory inside the Flash home.
pub const DIR: &str = "enrolled";

/// Where the record for `workspace` lives.
pub fn record_path(home: &Path, workspace: &Path) -> Result<PathBuf> {
    Ok(home
        .join(DIR)
        .join(project::project_id(home, workspace)?.to_hex()))
}

/// Write the record, replacing an older one. Call when enrolment succeeds.
pub fn refresh(home: &Path, workspace: &Path) -> Result<()> {
    let id = project::project_id(home, workspace)?;
    let canonical = std::fs::canonicalize(workspace)
        .with_context(|| format!("canonicalize workspace {}", workspace.display()))?;
    write(home, id, &canonical)
}

/// Write the record for a known project id.
pub(crate) fn write(home: &Path, id: ObjectId, canonical: &Path) -> Result<()> {
    let mut contents = format!("{}\n", now_ms()).into_bytes();
    contents.extend_from_slice(&path_bytes(canonical));
    project::write_private_atomic(&home.join(DIR).join(id.to_hex()), &contents)?;
    enrolled_marks::note(home, id, canonical);
    Ok(())
}

/// The id a record names `canonical` under. Damaged records are passed over
/// here so that one cannot block every other project; the shims report them.
pub(crate) fn id_recorded_for(home: &Path, canonical: &Path) -> Result<Option<ObjectId>> {
    let directory = home.join(DIR);
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", directory.display())),
    };
    let wanted = path_bytes(canonical);
    for entry in entries {
        let entry = entry.with_context(|| format!("read {} entry", directory.display()))?;
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let id = entry
            .file_name()
            .to_str()
            .and_then(|name| ObjectId::from_hex(name).ok());
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        if bytes.splitn(2, |byte| *byte == b'\n').nth(1) == Some(wanted.as_slice())
            && let Some(id) = id
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Write the record only if there is none. This fills it in for a project
/// enrolled before records existed, the first time a guarded command runs.
pub fn ensure(home: &Path, workspace: &Path) -> Result<()> {
    if !recorded(home, workspace)? {
        return refresh(home, workspace);
    }
    // A project recorded before the second note existed gets one now.
    let canonical = std::fs::canonicalize(workspace)
        .with_context(|| format!("canonicalize workspace {}", workspace.display()))?;
    enrolled_marks::note(home, project::project_id(home, workspace)?, &canonical);
    Ok(())
}

/// Whether Flash has a record or a note of enrolling this project. An error
/// other than "not found" is returned, so the guard blocks instead of guessing.
pub fn exists(home: &Path, workspace: &Path) -> Result<bool> {
    if recorded(home, workspace)? {
        return Ok(true);
    }
    let canonical = std::fs::canonicalize(workspace)
        .with_context(|| format!("canonicalize workspace {}", workspace.display()))?;
    Ok(vanished(home)?.iter().any(|(_, noted)| *noted == canonical))
}

/// Noted projects whose vault is gone. A vault still there belongs to a folder
/// that was moved, so nothing was lost at its old path.
fn vanished(home: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    Ok(enrolled_marks::noted(home)?
        .into_iter()
        .map(|(id, workspace)| (home.join("projects").join(id), workspace))
        .filter(|(vault, _)| !vault.is_dir())
        .collect())
}

fn recorded(home: &Path, workspace: &Path) -> Result<bool> {
    let path = record_path(home, workspace)?;
    match std::fs::symlink_metadata(&path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

/// Read the durable enrolment records, including projects whose vault has
/// disappeared. The rm/mv shims use these records to fail closed rather than
/// silently treating a deleted vault as a project Flash never protected.
pub(crate) fn recorded_projects(home: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut projects = records(home)?;
    for (vault, workspace) in vanished(home)? {
        if !projects.iter().any(|(_, seen)| *seen == workspace) {
            projects.push((vault, workspace));
        }
    }
    projects.sort();
    Ok(projects)
}

fn records(home: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    let directory = home.join(DIR);
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("read {}", directory.display())),
    };

    let mut projects = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("read {} entry", directory.display()))?;
        let record = entry.path();
        let metadata = std::fs::symlink_metadata(&record)
            .with_context(|| format!("stat enrolment record {}", record.display()))?;
        if !metadata.file_type().is_file() {
            anyhow::bail!(
                "enrolment record {} is not a regular file",
                record.display()
            );
        }
        let bytes = std::fs::read(&record)
            .with_context(|| format!("read enrolment record {}", record.display()))?;
        let Some(separator) = bytes.iter().position(|byte| *byte == b'\n') else {
            anyhow::bail!("enrolment record {} is malformed", record.display());
        };
        let timestamp = std::str::from_utf8(&bytes[..separator])
            .ok()
            .and_then(|value| value.parse::<u64>().ok());
        if timestamp.is_none() {
            anyhow::bail!(
                "enrolment record {} has an invalid timestamp",
                record.display()
            );
        }
        let workspace = project::path_from_bytes(&bytes[separator + 1..])?;
        if !workspace.is_absolute() {
            anyhow::bail!(
                "enrolment record {} has a non-absolute workspace path",
                record.display()
            );
        }
        let id = record
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "enrolment record {} has an invalid project id",
                    record.display()
                )
            })?;
        projects.push((home.join("projects").join(id), workspace));
    }
    Ok(projects)
}

fn now_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}
