//! A checkpoint scans the workspace, captures what it found, then checks that
//! nothing moved while it worked. These tests pin what that check must catch,
//! so it can be made cheaper without letting a changed workspace through.
//!
//! The guard tests pass today and must keep passing. The listing-count test
//! fails today: the second pass lists every directory again, and a quiet
//! directory (one whose own timestamps show no entry was added or removed)
//! does not need it.
//!
//! The swap-file tests pin the other direction. A file made and removed again
//! leaves the same entries, so it must not fail a save: the timestamps of the
//! directory that held it are not evidence of a change, because every entry
//! is compared on its own. A file touched, rewritten or replaced is still a
//! change to that entry, whatever its bytes end up as, and is still rejected.
//!
//! Files created by a test have a fresh ctime that cannot be set back, so the
//! "settled" variants sleep past the 1 s racy window. The "fresh" variants
//! run inside it, where the check must fall back to looking at the bytes and
//! at the directory listing.

use std::cell::Cell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use tempfile::{TempDir, tempdir};

use super::build_tree_parts;
use crate::error::Error;
use crate::vault::{StatCache, Vault};
use crate::workspace::ScanPolicy;
use crate::workspace::scan::set_before_read_dir_hook;

const DIRS: usize = 3;
const FILES_PER_DIR: usize = 4;
const ORIGINAL: &[u8] = b"original-bytes";
const TAMPERED: &[u8] = b"tampered-bytes";

#[derive(Clone, Copy)]
enum Change {
    AddFile,
    RemoveFile,
    RewriteSameSizeKeepMtime,
    /// Make and remove a file: the directory's timestamps move, nothing else.
    SwapFileMadeAndRemoved,
    /// Bump a file's mtime and ctime without touching its bytes.
    TouchKeepBytes,
    /// Replace a file with a new inode holding the same bytes (write a temp
    /// file, rename it over the original), as many editors save.
    ReplaceSameBytes,
    /// Rewrite a file with different bytes and a fresh mtime.
    RewriteDifferentBytes,
    /// Make a file executable, which changes its kind.
    MakeExecutable,
    /// Change a directory's permissions.
    ChmodDirectory,
}

struct Fixture {
    _temp: TempDir,
    workspace: PathBuf,
    vault: Vault,
}

/// Clears the read-dir hook even when an assertion fails.
struct HookGuard;

impl Drop for HookGuard {
    fn drop(&mut self) {
        set_before_read_dir_hook(None);
    }
}

fn fixture(settled: bool) -> Fixture {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    for dir in 0..DIRS {
        let path = workspace.join(format!("d{dir}"));
        fs::create_dir_all(&path).expect("create directory");
        for file in 0..FILES_PER_DIR {
            fs::write(path.join(format!("f{file}")), ORIGINAL).expect("write file");
        }
    }
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    if settled {
        std::thread::sleep(Duration::from_millis(1_100));
    }
    Fixture {
        _temp: temp,
        workspace,
        vault,
    }
}

fn save(fx: &Fixture) -> Result<(), Error> {
    build_tree_parts(
        &fx.vault,
        &fx.workspace,
        &ScanPolicy::checkpoint(),
        &mut StatCache::new(),
        &HashMap::new(),
    )
    .map(|_| ())
}

fn apply(workspace: &Path, dir: &Path, change: Change) {
    let dir = workspace.join(dir);
    match change {
        Change::AddFile => fs::write(dir.join("added"), ORIGINAL).expect("add file"),
        Change::RemoveFile => fs::remove_file(dir.join("f0")).expect("remove file"),
        Change::RewriteSameSizeKeepMtime => {
            let path = dir.join("f0");
            let mtime = fs::metadata(&path)
                .and_then(|metadata| metadata.modified())
                .expect("read mtime");
            fs::write(&path, TAMPERED).expect("rewrite file");
            fs::File::options()
                .write(true)
                .open(&path)
                .and_then(|file| file.set_modified(mtime))
                .expect("restore mtime");
        }
        Change::SwapFileMadeAndRemoved => {
            let swap = dir.join(".f0.swp");
            fs::write(&swap, ORIGINAL).expect("make swap file");
            fs::remove_file(&swap).expect("remove swap file");
        }
        Change::TouchKeepBytes => {
            fs::File::options()
                .write(true)
                .open(dir.join("f0"))
                .and_then(|file| file.set_modified(std::time::SystemTime::now()))
                .expect("touch file");
        }
        Change::ReplaceSameBytes => {
            let temp = dir.join(".f0.tmp");
            fs::write(&temp, ORIGINAL).expect("write replacement");
            fs::rename(&temp, dir.join("f0")).expect("rename over original");
        }
        Change::RewriteDifferentBytes => {
            fs::write(dir.join("f0"), b"different, and longer, bytes").expect("rewrite file");
        }
        Change::MakeExecutable => {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.join("f0"), fs::Permissions::from_mode(0o755))
                .expect("chmod file");
        }
        Change::ChmodDirectory => {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("chmod directory");
        }
    }
}

/// Run a save and apply `change` to the first directory the scan finishes, at
/// the moment it starts on the second. Directories are scanned depth first, so
/// the first one is fully listed and its files already stat-ed by then,
/// whatever order the filesystem returns them in.
fn save_with_change(settled: bool, change: Change) -> Result<(), Error> {
    let fx = fixture(settled);
    let workspace = fx.workspace.clone();
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut applied = false;
    let _guard = HookGuard;
    set_before_read_dir_hook(Some(Box::new(move |relative| {
        if applied {
            return;
        }
        seen.push(relative.to_path_buf());
        if seen.len() == 2 {
            apply(&workspace, &seen[0], change);
            applied = true;
        }
    })));
    save(&fx)
}

fn assert_rejected(settled: bool, change: Change) {
    assert!(
        matches!(
            save_with_change(settled, change),
            Err(Error::WorkspaceChanged { .. })
        ),
        "a change made while the checkpoint was running must be rejected"
    );
}

fn assert_accepted(settled: bool, change: Change) {
    if let Err(error) = save_with_change(settled, change) {
        panic!("a change that leaves the same entries and bytes must not fail the save: {error}");
    }
}

#[test]
fn quiet_workspace_saves() {
    for settled in [true, false] {
        save(&fixture(settled)).expect("an unchanged workspace saves");
    }
}

#[test]
fn file_added_during_save_is_rejected_when_settled() {
    assert_rejected(true, Change::AddFile);
}

#[test]
fn file_added_during_save_is_rejected_when_fresh() {
    assert_rejected(false, Change::AddFile);
}

#[test]
fn file_removed_during_save_is_rejected_when_settled() {
    assert_rejected(true, Change::RemoveFile);
}

#[test]
fn file_removed_during_save_is_rejected_when_fresh() {
    assert_rejected(false, Change::RemoveFile);
}

#[test]
fn same_size_rewrite_with_old_mtime_is_rejected_when_settled() {
    assert_rejected(true, Change::RewriteSameSizeKeepMtime);
}

#[test]
fn same_size_rewrite_with_old_mtime_is_rejected_when_fresh() {
    assert_rejected(false, Change::RewriteSameSizeKeepMtime);
}

#[test]
fn swap_file_made_and_removed_during_save_is_accepted_when_settled() {
    assert_accepted(true, Change::SwapFileMadeAndRemoved);
}

#[test]
fn swap_file_made_and_removed_during_save_is_accepted_when_fresh() {
    assert_accepted(false, Change::SwapFileMadeAndRemoved);
}

#[test]
fn file_touched_during_save_is_still_rejected() {
    assert_rejected(true, Change::TouchKeepBytes);
}

#[test]
fn file_replaced_by_identical_bytes_during_save_is_still_rejected() {
    assert_rejected(true, Change::ReplaceSameBytes);
}

#[test]
fn different_bytes_with_a_fresh_mtime_are_rejected_when_settled() {
    assert_rejected(true, Change::RewriteDifferentBytes);
}

#[test]
fn different_bytes_with_a_fresh_mtime_are_rejected_when_fresh() {
    assert_rejected(false, Change::RewriteDifferentBytes);
}

#[test]
fn file_made_executable_during_save_is_rejected() {
    assert_rejected(true, Change::MakeExecutable);
}

#[test]
fn directory_mode_change_during_save_is_rejected() {
    assert_rejected(true, Change::ChmodDirectory);
}

#[test]
fn second_pass_does_not_list_quiet_directories_again() {
    let fx = fixture(true);
    let listed = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&listed);
    let _guard = HookGuard;
    set_before_read_dir_hook(Some(Box::new(move |_| counter.set(counter.get() + 1))));
    save(&fx).expect("an unchanged workspace saves");
    assert_eq!(
        listed.get(),
        DIRS,
        "each quiet directory should be listed once (by the first scan), not twice"
    );
}
