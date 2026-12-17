use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

const GIT_LOCK_WAIT: Duration = Duration::from_secs(5);
const GIT_LOCK_POLL: Duration = Duration::from_millis(100);

pub(super) fn wait_for_git_locks(git_dir: &Path) -> Result<()> {
    let deadline = Instant::now() + GIT_LOCK_WAIT;
    loop {
        match find_git_lock(git_dir)? {
            None => return Ok(()),
            Some(lock) if Instant::now() >= deadline => {
                bail!(
                    "Git lock file {} did not clear within 5 seconds; finish or remove the Git operation and retry",
                    lock.display()
                );
            }
            Some(_) => std::thread::sleep(GIT_LOCK_POLL),
        }
    }
}

fn find_git_lock(dir: &Path) -> Result<Option<PathBuf>> {
    let entries = fs::read_dir(dir)
        .with_context(|| format!("read Git metadata directory {}", dir.display()))?;
    for entry in entries {
        let entry =
            entry.with_context(|| format!("read Git metadata directory {}", dir.display()))?;
        let file_type = entry
            .file_type()
            .with_context(|| format!("stat {}", entry.path().display()))?;
        if file_type.is_dir() {
            if entry.file_name() == OsStr::new("objects") {
                continue;
            }
            if let Some(lock) = find_git_lock(&entry.path())? {
                return Ok(Some(lock));
            }
        } else if file_type.is_file() && ends_with_lock(&entry.file_name()) {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn ends_with_lock(name: &OsStr) -> bool {
    use std::os::unix::ffi::OsStrExt;

    name.as_bytes().ends_with(b".lock")
}

#[cfg(not(unix))]
fn ends_with_lock(name: &OsStr) -> bool {
    name.to_string_lossy().ends_with(".lock")
}
