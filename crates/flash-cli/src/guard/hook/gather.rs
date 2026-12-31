//! The files to copy for what is at risk, within limits one call can bear.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use super::uncovered::AtRisk;

const LARGEST_FILE: u64 = 50 * 1024 * 1024;
const MOST_BYTES: u64 = 200 * 1024 * 1024;
const MOST_FILES: usize = 2000;
const MOST_SEEN: usize = 20_000;

/// Folders that only hold what can be fetched again, or was thrown away.
const PASSED_OVER: &[&str] = &[".cache", "node_modules", ".Trash"];

#[derive(Default)]
pub(crate) struct Gathered {
    pub(crate) files: Vec<PathBuf>,
    /// Left out, with why.
    pub(crate) left_out: Vec<(PathBuf, &'static str)>,
    /// Folders where a program runs, of which only named files are copied.
    pub(crate) unnamed: Vec<PathBuf>,
    taken: HashSet<PathBuf>,
    bytes: u64,
    seen: usize,
}

/// Named files first, then named folders, the home folder's before those
/// outside it. A folder a program only runs in is not copied: it is reported
/// instead.
/// Folders are read a level at a time, so that what is near the top is in
/// before a limit is reached. `skip` names folders never copied.
pub(crate) fn gather(risk: &AtRisk, skip: &[PathBuf]) -> Gathered {
    let mut out = Gathered::default();
    let (folders, files): (Vec<_>, Vec<_>) = risk
        .named
        .iter()
        .chain(&risk.outside)
        .partition(|path| path.symlink_metadata().is_ok_and(|meta| meta.is_dir()));
    let skipped = |path: &Path| {
        skip.iter()
            .chain(&risk.roots)
            .any(|no| path.starts_with(no))
    };
    for file in files {
        if !skipped(file) {
            out.take(file);
        }
    }
    for folder in &folders {
        // Naming the home folder copies it, but not all of the system.
        if risk.broad(folder) && !folder.starts_with(&risk.user) {
            out.leave(folder.to_path_buf(), "too broad a folder to copy");
        } else {
            out.walk(folder, true, &skipped);
        }
    }
    for folder in &risk.ran_in {
        // The files lying in the home folder itself are still copied.
        if *folder == risk.user {
            out.walk(folder, false, &skipped);
        } else if !skipped(folder) && !folders.iter().any(|named| folder.starts_with(named)) {
            out.unnamed.push(folder.clone());
        }
    }
    for folder in &risk.outside_ran_in {
        if !skipped(folder) && !folders.iter().any(|named| folder.starts_with(named)) {
            out.unnamed.push(folder.clone());
        }
    }
    out
}

/// Files already named one by one, within the same limits.
pub(crate) fn gather_files(files: &[PathBuf]) -> Gathered {
    let mut out = Gathered::default();
    for file in files {
        out.take(file);
    }
    out
}

impl Gathered {
    fn walk(&mut self, start: &Path, deep: bool, skipped: &dyn Fn(&Path) -> bool) {
        let mut folders = VecDeque::from([start.to_path_buf()]);
        while let Some(folder) = folders.pop_front() {
            if skipped(&folder) {
                continue;
            }
            let Ok(entries) = fs::read_dir(&folder) else {
                self.leave(folder, "could not be read");
                continue;
            };
            for entry in entries.flatten() {
                self.seen += 1;
                if self.seen > MOST_SEEN || self.files.len() >= MOST_FILES {
                    self.leave(start.to_path_buf(), "has more files than one call copies");
                    return;
                }
                let path = entry.path();
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    if !skipped(&path) {
                        self.take(&path);
                    }
                } else if deep {
                    let name = entry.file_name();
                    if PASSED_OVER.iter().any(|over| name == *over) {
                        self.leave(path, "a cache or trash folder");
                    } else {
                        folders.push_back(path);
                    }
                }
            }
        }
    }

    fn take(&mut self, path: &Path) {
        if self.taken.contains(path) {
            return;
        }
        let Ok(meta) = path.symlink_metadata() else {
            return;
        };
        let size = meta.len();
        if !meta.is_file() && !meta.is_symlink() {
            self.leave(path.to_path_buf(), "not a regular file");
        } else if size > LARGEST_FILE {
            self.leave(path.to_path_buf(), "over 50 MiB");
        } else if self.files.len() >= MOST_FILES || self.bytes + size > MOST_BYTES {
            self.leave(path.to_path_buf(), "over the limit for one call");
        } else {
            self.bytes += size;
            self.taken.insert(path.to_path_buf());
            self.files.push(path.to_path_buf());
        }
    }

    fn leave(&mut self, path: PathBuf, why: &'static str) {
        if !self.left_out.iter().any(|(seen, _)| *seen == path) {
            self.left_out.push((path, why));
        }
    }
}
