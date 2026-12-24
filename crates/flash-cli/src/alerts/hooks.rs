//! Whether the shell hook `flash setup` wrote is still in the shell files.
//!
//! The hook is what puts Flash's `git` first on `PATH`, so a shell file that
//! loses it leaves new shells unguarded. The daemon remembers which files it has
//! seen with this home's block (`SHELL_HOOKS` in the Flash home) and speaks up
//! once when one of them no longer holds it, also after a restart. A file that
//! never had this home's block is left alone. The block must be missing on two
//! passes in a row, so an editor that replaces the file while saving does not
//! raise an alarm. A file that cannot be read says nothing either way.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::Alerts;
use crate::project;
use crate::setup::{earlier_hook_block, find_block, hook_block};

/// File in the Flash home naming the shell files seen with the hook, separated
/// by NUL bytes.
pub(super) const HOOKS_RECORD: &str = "SHELL_HOOKS";

const REMOVED_TITLE: &str = "Flash shell hook was removed";

/// What the daemon keeps between passes.
#[derive(Default)]
pub(super) struct ShellHooks {
    files: Vec<PathBuf>,
    /// Recorded files found without the block on the last pass.
    missed: HashSet<PathBuf>,
}

enum Hook {
    Present,
    Absent,
    Unknown,
}

fn hook_state(file: &Path, accepted: &[Vec<u8>]) -> Hook {
    // Only a regular file is read: a FIFO or a device put in its place would
    // otherwise stall the daemon.
    match fs::metadata(file) {
        Ok(metadata) if !metadata.is_file() => return Hook::Absent,
        Err(error) if error.kind() == ErrorKind::NotFound => return Hook::Absent,
        Err(_) => return Hook::Unknown,
        Ok(_) => {}
    }
    let Ok(bytes) = fs::read(file) else {
        return Hook::Unknown;
    };
    match find_block(&bytes) {
        Ok(Some((start, end))) if accepted.iter().any(|b| bytes.get(start..end) == Some(b)) => {
            Hook::Present
        }
        _ => Hook::Absent,
    }
}

fn recorded_files(record: &Path) -> Vec<PathBuf> {
    fs::read(record)
        .unwrap_or_default()
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .filter_map(|name| project::path_from_bytes(name).ok())
        .collect()
}

impl Alerts {
    /// Also watch these shell files for the managed hook block.
    pub fn watch_shell_files(&mut self, files: Vec<PathBuf>) {
        self.hooks.files = files;
    }

    pub(super) fn watch_shell_hooks(&mut self, home: &Path) {
        let env_path = home.join("env.sh");
        let record = home.join(HOOKS_RECORD);
        let recorded = recorded_files(&record);
        let mut keep = recorded.clone();
        let unrecorded = self.hooks.files.iter().filter(|f| !recorded.contains(f));
        let files: Vec<PathBuf> = recorded.iter().chain(unrecorded).cloned().collect();
        for file in files {
            let (Ok(current), Ok(earlier)) = (
                hook_block(&file, &env_path),
                earlier_hook_block(&file, &env_path),
            ) else {
                continue;
            };
            match hook_state(&file, &[current, earlier]) {
                Hook::Present => {
                    self.hooks.missed.remove(&file);
                    if !keep.contains(&file) {
                        keep.push(file);
                    }
                }
                Hook::Absent if keep.contains(&file) => {
                    // The first miss only marks the file.
                    if self.hooks.missed.insert(file.clone()) {
                        continue;
                    }
                    self.hooks.missed.remove(&file);
                    keep.retain(|kept| kept != &file);
                    (self.sink)(
                        REMOVED_TITLE,
                        &format!(
                            "{} no longer has Flash's hook block (removed or changed); new shells may run Git without Flash. Run `flash setup` to put it back",
                            file.display()
                        ),
                    );
                }
                Hook::Absent => {}
                Hook::Unknown => {
                    self.hooks.missed.remove(&file);
                }
            }
        }
        if keep != recorded {
            let names: Vec<Vec<u8>> = keep.iter().map(|f| project::path_bytes(f)).collect();
            // Best effort: without the record the next start learns it again.
            let _ = project::write_private_atomic(&record, &names.join(&0));
        }
    }
}
