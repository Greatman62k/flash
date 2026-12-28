#![forbid(unsafe_code)]

//! The two-step first snapshot: source first, then the folders the timeline
//! skips.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use flash_engine::backfill::{
    SOURCE_ONLY_LABEL, backfill, checkpoint_source_locked, needs_deferral,
};
use flash_engine::progress::Progress;
use flash_engine::vault::StatCache;
use flash_engine::{
    ObjectId, SnapshotKind, Vault, checkpoint, preview_restore_filtered, restore_in_place,
    restore_to_new_dir,
};
use tempfile::{TempDir, tempdir};

struct Project {
    temp: TempDir,
    workspace: PathBuf,
    vault: Vault,
}

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, content).expect("write");
}

fn project() -> Project {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("ws");
    write(&workspace, "src/a.rs", "source");
    write(&workspace, ".env", "KEY=1");
    write(&workspace, "node_modules/x/index.js", "library");
    write(&workspace, "build/out.o", "artifact");
    write(&workspace, "build/kept.rs", "tracked");
    let vault = Vault::create(&temp.path().join("vault")).expect("vault");
    Project {
        temp,
        workspace,
        vault,
    }
}

fn save_source(p: &Project) -> ObjectId {
    let _lock = p.vault.lock().expect("lock");
    let tracked = vec![PathBuf::from("build/kept.rs")];
    checkpoint_source_locked(&p.vault, &p.workspace, tracked).expect("source")
}

#[test]
fn the_first_step_saves_source_env_and_tracked_files_only() {
    let p = project();
    assert!(needs_deferral(&p.workspace));
    let id = save_source(&p);

    let snapshot = p.vault.read_snapshot(id).expect("snapshot");
    assert_eq!(snapshot.label.as_deref(), Some(SOURCE_ONLY_LABEL));
    let out = p.temp.path().join("out");
    restore_to_new_dir(&p.vault, id, &out).expect("restore");
    for saved in ["src/a.rs", ".env", "build/kept.rs"] {
        assert!(out.join(saved).is_file(), "{saved}");
    }
    assert!(!out.join("node_modules").exists());
    assert!(!out.join("build/out.o").exists());
}

#[test]
fn the_second_step_saves_everything() {
    let p = project();
    save_source(&p);

    let id = backfill(&p.vault, &p.workspace, &|| true, &|_, _| {}, &|| {})
        .expect("backfill")
        .expect("not stopped");

    assert_eq!(p.vault.read_head().expect("head"), Some(id));
    let out = p.temp.path().join("out");
    restore_to_new_dir(&p.vault, id, &out).expect("restore");
    assert!(out.join("node_modules/x/index.js").is_file());
    assert!(out.join("build/out.o").is_file());
}

#[test]
fn a_stopped_second_step_leaves_head_alone() {
    let p = project();
    let source = save_source(&p);
    assert_eq!(
        backfill(&p.vault, &p.workspace, &|| false, &|_, _| {}, &|| {}).expect("backfill"),
        None
    );
    assert_eq!(p.vault.read_head().expect("head"), Some(source));
}

#[test]
fn exact_restore_of_a_source_snapshot_keeps_the_folders_it_never_held() {
    let p = project();
    let id = save_source(&p);
    write(&p.workspace, "src/extra.rs", "added later");
    write(&p.workspace, "new/node_modules/y.js", "added later");

    let preview = preview_restore_filtered(&p.vault, id, &p.workspace, true, &[]).expect("preview");
    assert_eq!(preview.changes.len(), 1, "{:?}", preview.changes);
    restore_in_place(&p.vault, id, &p.workspace, true).expect("restore");

    assert!(!p.workspace.join("src/extra.rs").exists());
    for kept in [
        "node_modules/x/index.js",
        "build/out.o",
        "new/node_modules/y.js",
    ] {
        assert!(p.workspace.join(kept).is_file(), "{kept}");
    }
}

#[test]
fn a_save_that_skips_folders_keeps_their_cache_entries() {
    let p = project();
    let file = p.workspace.join("node_modules/x/index.js");
    checkpoint(&p.vault, &p.workspace, SnapshotKind::Manual, None).expect("full");
    let cache_path = p.vault.root().join("cache");
    let has_entry = || {
        let bytes = fs::read(&cache_path).expect("cache bytes");
        let encoded_path = file.as_os_str().as_encoded_bytes();
        bytes
            .windows(encoded_path.len())
            .any(|window| window == encoded_path)
    };
    assert!(has_entry(), "the full checkpoint did not cache the file");

    save_source(&p);

    assert!(has_entry(), "the skipped file was dropped from the cache");
}

#[test]
fn a_save_counts_the_files_it_has_to_copy() {
    let p = project();
    let progress = Progress::default();
    let _counting = progress.install();

    checkpoint(&p.vault, &p.workspace, SnapshotKind::Manual, None).expect("full");

    // source, .env, the library file and the two build files
    assert_eq!(progress.files(), (5, 5));
}

#[test]
fn the_second_step_reports_how_far_it_is() {
    let p = project();
    // Past the racy window, or the tracked file is rightly copied again.
    thread::sleep(Duration::from_millis(1100));
    save_source(&p);
    let tracked = p.workspace.join("build/kept.rs");
    let tracked_metadata = fs::metadata(&tracked).expect("tracked file metadata");
    let tracked_is_cached = StatCache::load(&p.vault.root().join("cache"))
        .expect("cache")
        .lookup(&tracked, &tracked_metadata)
        .is_some();
    let seen = RefCell::new(Vec::new());

    backfill(
        &p.vault,
        &p.workspace,
        &|| true,
        &|done, total| seen.borrow_mut().push((done, total)),
        &|| {},
    )
    .expect("backfill");

    // Backfill reports cache misses. An untrusted entry is recopied even when
    // the source-only snapshot already included that tracked file.
    let total = if tracked_is_cached { 2 } else { 3 };
    assert_eq!(seen.into_inner(), [(0, total), (total, total)]);
}
