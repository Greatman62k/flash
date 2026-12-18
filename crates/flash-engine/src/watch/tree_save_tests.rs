//! An incremental save must cost time in proportion to the paths it changes,
//! not to the number of directories in the workspace, and must still produce
//! exactly the tree a full build would.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::{TempDir, tempdir};

use super::incremental::incremental_tree;
use super::node::{TreeEdit, io_counts, reset_io_counts};
use crate::checkpoint::build_tree_report;
use crate::types::ObjectId;
use crate::vault::cache::FileFingerprint;
use crate::vault::{EntryKind, ObjectKind, Tree, Vault};
use crate::workspace::{ScanPolicy, ScannedEntry};

const WIDE_DIRECTORIES: usize = 20;

struct Fixture {
    _temp: TempDir,
    workspace: PathBuf,
    vault: Vault,
    policy: ScanPolicy,
}

fn write(workspace: &Path, relative: &str, contents: &str) {
    let path = workspace.join(relative);
    fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
    fs::write(path, contents).expect("write file");
}

/// `app` and `top.txt` beside `wide`, which has many sibling directories that
/// each hold a file and a nested directory.
fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    write(&workspace, "app/main.rs", "fn main() {}\n");
    write(&workspace, "app/util.rs", "fn util() {}\n");
    write(&workspace, "top.txt", "top\n");
    for index in 0..WIDE_DIRECTORIES {
        write(&workspace, &format!("wide/d{index:02}/f.txt"), "file\n");
        write(
            &workspace,
            &format!("wide/d{index:02}/inner/g.txt"),
            "deep\n",
        );
    }
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    Fixture {
        _temp: temp,
        workspace,
        vault,
        policy: ScanPolicy::checkpoint(),
    }
}

fn full_root(fx: &Fixture) -> ObjectId {
    build_tree_report(&fx.vault, &fx.workspace, &fx.policy)
        .expect("full build")
        .root_tree
}

struct Saved {
    root: ObjectId,
    directories_read: usize,
    directories_written: usize,
}

fn incremental(fx: &Fixture, previous: ObjectId, events: &[&str]) -> Saved {
    let events: Vec<PathBuf> = events.iter().map(PathBuf::from).collect();
    reset_io_counts();
    let (root, _) = incremental_tree(&fx.vault, &fx.workspace, previous, &events, &fx.policy)
        .expect("incremental build");
    let (directories_read, directories_written) = io_counts();
    Saved {
        root,
        directories_read,
        directories_written,
    }
}

/// Assert the save matches a full build and touched at most `limit`
/// directories in each direction.
fn assert_lean_and_exact(fx: &Fixture, saved: &Saved, limit: usize) {
    assert!(
        saved.directories_read <= limit,
        "read {} directories, expected at most {limit}",
        saved.directories_read
    );
    assert!(
        saved.directories_written <= limit,
        "wrote {} directories, expected at most {limit}",
        saved.directories_written
    );
    assert_eq!(saved.root, full_root(fx));
}

#[test]
fn a_file_edit_touches_only_the_directories_on_its_path() {
    let fx = fixture();
    let previous = full_root(&fx);
    write(&fx.workspace, "app/main.rs", "fn main() { changed(); }\n");

    let saved = incremental(&fx, previous, &["app/main.rs"]);

    // The root and `app`; none of the wide directories.
    assert_lean_and_exact(&fx, &saved, 2);
    assert_ne!(saved.root, previous);
}

#[test]
fn a_root_level_edit_touches_only_the_root() {
    let fx = fixture();
    let previous = full_root(&fx);
    write(&fx.workspace, "top.txt", "changed\n");

    let saved = incremental(&fx, previous, &["top.txt"]);

    assert_lean_and_exact(&fx, &saved, 1);
}

#[test]
fn a_new_file_in_a_directory_nobody_loaded_before() {
    let fx = fixture();
    let previous = full_root(&fx);
    write(&fx.workspace, "wide/d07/new.txt", "new\n");

    let saved = incremental(&fx, previous, &["wide/d07/new.txt"]);

    // Root, `wide` and `d07`; its sibling directories stay as they were.
    assert_lean_and_exact(&fx, &saved, 3);
}

#[test]
fn deleting_a_directory_reads_only_its_ancestors() {
    let fx = fixture();
    let previous = full_root(&fx);
    fs::remove_dir_all(fx.workspace.join("wide/d05")).expect("remove directory");

    let saved = incremental(&fx, previous, &["wide/d05"]);

    // Root and `wide`. The removed directory is dropped without being read.
    assert_lean_and_exact(&fx, &saved, 2);
}

#[test]
fn an_event_that_changes_nothing_keeps_the_root() {
    let fx = fixture();
    let previous = full_root(&fx);

    let saved = incremental(&fx, previous, &["wide/d11/f.txt"]);

    assert_eq!(saved.root, previous);
    assert!(saved.directories_read <= 3, "{}", saved.directories_read);
}

#[test]
fn a_mode_change_on_an_unread_directory_keeps_its_contents() {
    let fx = fixture();
    let previous = full_root(&fx);
    reset_io_counts();
    let mut tree = TreeEdit::load(&fx.vault, previous).expect("load");
    let entry = ScannedEntry::new_for_test(
        PathBuf::from("wide/d03"),
        fx.workspace.join("wide/d03"),
        EntryKind::Directory,
        0o750,
        FileFingerprint::new_for_test(0, 0, 0, 0),
        None,
    );

    tree.insert_entry(&entry, ObjectId::from_bytes([0; 32]))
        .expect("insert");
    let root = tree.write().expect("write");

    // The root and `wide` are opened to reach `d03`; `d03` keeps its id and
    // gets the mode.
    assert!(io_counts().0 <= 2, "read {} directories", io_counts().0);
    let (old_mode, old_id) = wide_entry(&fx.vault, previous, "d03");
    let (new_mode, new_id) = wide_entry(&fx.vault, root, "d03");
    assert_eq!(new_id, old_id);
    assert_ne!(new_mode, old_mode);
    assert_eq!(new_mode, 0o750);
    assert_eq!(
        wide_entry(&fx.vault, root, "d04"),
        wide_entry(&fx.vault, previous, "d04")
    );
}

/// Mode and id of `name` inside the `wide` directory of `root`.
fn wide_entry(vault: &Vault, root: ObjectId, name: &str) -> (u32, ObjectId) {
    let child = |tree_id: ObjectId, name: &str| {
        let bytes = vault
            .read_object(ObjectKind::Tree, tree_id)
            .expect("read tree");
        let tree = Tree::decode(&bytes).expect("decode tree");
        let entry = tree
            .entries()
            .iter()
            .find(|entry| entry.name() == name.as_bytes())
            .expect("entry exists")
            .clone();
        (entry.mode(), entry.id())
    };
    let (_, wide) = child(root, "wide");
    child(wide, name)
}

#[test]
fn a_missing_unchanged_sibling_directory_fails_the_save() {
    let fx = fixture();
    // Identical directories share one stored object, so make `d07` unique:
    // deleting it must not remove the directory the edit passes through.
    write(&fx.workspace, "wide/d07/f.txt", "unique to d07\n");
    let previous = full_root(&fx);
    let (_, d07) = wide_entry(&fx.vault, previous, "d07");
    fs::remove_file(fx.vault.object_path(ObjectKind::Tree, d07)).expect("remove object");
    write(&fx.workspace, "wide/d03/new.txt", "new\n");

    let events = [PathBuf::from("wide/d03/new.txt")];
    let result = incremental_tree(&fx.vault, &fx.workspace, previous, &events, &fx.policy);

    assert!(
        result.is_err(),
        "a root that points at a missing directory was saved"
    );
}
