#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use flash_engine::vault::{ObjectKind, StatCache, Vault};
use flash_engine::workspace::{ScanPolicy, capture_file, scan_workspace, scan_workspace_report};
use flash_engine::{EntryKind, Error, ObjectId};
use tempfile::tempdir;

#[test]
fn scan_includes_hidden_git_and_ignored_folders_but_skips_git_locks() {
    let temp = tempdir().expect("temp dir");
    let root = temp.path().join("workspace");
    fs::create_dir_all(root.join(".git")).expect("create .git");
    fs::create_dir_all(root.join("node_modules/pkg")).expect("create node_modules");
    fs::create_dir_all(root.join("sub")).expect("create sub");
    fs::write(root.join("a.txt"), b"a").expect("write a");
    fs::write(root.join(".hidden"), b"h").expect("write hidden");
    fs::write(root.join(".git/HEAD"), b"ref: refs/heads/main\n").expect("write HEAD");
    fs::write(root.join(".git/index.lock"), b"lock").expect("write lock");
    fs::write(root.join("node_modules/pkg/index.js"), b"ignored").expect("write ignored");
    fs::write(root.join("sub/b.txt"), b"b").expect("write b");
    #[cfg(unix)]
    std::os::unix::fs::symlink("a.txt", root.join("link")).expect("create symlink");

    let entries = scan_workspace(&root, &ScanPolicy::checkpoint()).expect("scan workspace");
    let paths: Vec<PathBuf> = entries
        .iter()
        .map(|entry| entry.relative_path().to_path_buf())
        .collect();

    assert!(paths.contains(&PathBuf::from(".git/HEAD")));
    assert!(!paths.contains(&PathBuf::from(".git/index.lock")));
    assert!(paths.contains(&PathBuf::from(".hidden")));
    assert!(paths.contains(&PathBuf::from("node_modules/pkg/index.js")));
    assert!(paths.contains(&PathBuf::from("sub/b.txt")));
    assert!(paths.contains(&PathBuf::from("a.txt")));

    #[cfg(unix)]
    {
        let link = entries
            .iter()
            .find(|entry| entry.relative_path() == Path::new("link"))
            .expect("symlink entry");
        assert_eq!(link.kind(), EntryKind::Symlink);
    }
}

#[test]
fn stat_cache_round_trips_and_rehashes_racy_entries() {
    let temp = tempdir().expect("temp dir");
    let path = temp.path().join("file");
    fs::write(&path, b"content").expect("write file");
    let metadata = fs::metadata(&path).expect("stat file");
    let id = ObjectId::from_content(b"content");

    let mut cache = StatCache::new();
    cache.insert_at(path.clone(), &metadata, id, u64::MAX);
    assert_eq!(cache.lookup(&path, &metadata), Some(id));

    let cache_path = temp.path().join("cache");
    cache.save(&cache_path).expect("save cache");
    let loaded = StatCache::load(&cache_path).expect("load cache");
    assert_eq!(loaded.lookup(&path, &metadata), Some(id));

    let mut racy = StatCache::new();
    racy.insert_at(path.clone(), &metadata, id, 0);
    assert_eq!(racy.lookup(&path, &metadata), None);
}

#[test]
fn capture_file_stores_blob_and_returns_the_same_id() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let source = temp.path().join("source");
    fs::write(&source, b"hello").expect("write source");
    let mut cache = StatCache::new();

    let first = capture_file(&vault, &source, &mut cache).expect("capture first");
    assert_eq!(first, ObjectId::from_content(b"hello"));
    assert_eq!(
        vault
            .read_object(ObjectKind::Blob, first)
            .expect("read blob"),
        b"hello"
    );

    let second = capture_file(&vault, &source, &mut cache).expect("capture second");
    assert_eq!(second, first);
}

/// Fill values count the writer's passes, so every state the file can be in is
/// recognisable: `[pass p ... | pass p-1 ...]`. 251 is prime and fits a byte.
const PASS_MODULUS: u64 = 251;

fn pass_value(pass: u64) -> u8 {
    (pass % PASS_MODULUS) as u8
}

/// A capture may hold only bytes that the file really had at one instant.
///
/// A file rewritten in place from the start is never all one value part-way
/// through, and a capture taken while the writer is descheduled for the whole
/// capture is a correct copy of that part-way state. What a capture must never
/// hold is a splice of two moments: more than two runs, or an older pass in
/// front of a newer one. Reading forward, a copy that raced the writer shows
/// exactly that.
fn assert_is_a_state_the_file_had(bytes: &[u8]) {
    let mut runs: Vec<(u8, usize)> = Vec::new();
    for &byte in bytes {
        match runs.last_mut() {
            Some((value, length)) if *value == byte => *length += 1,
            _ => runs.push((byte, 1)),
        }
    }
    match runs.as_slice() {
        [_] => {}
        [(newer, _), (older, _)] => {
            let expected_older = (u64::from(*newer) + PASS_MODULUS - 1) % PASS_MODULUS;
            assert_eq!(
                u64::from(*older),
                expected_older,
                "captured an older pass ahead of a newer one: {runs:?}"
            );
        }
        _ => panic!("captured bytes from more than two moments: {runs:?}"),
    }
}

#[test]
fn a_file_rewritten_mid_read_is_never_accepted() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let source = temp.path().join("source");
    const SIZE: usize = 4 * 1024 * 1024;
    fs::write(&source, vec![pass_value(0); SIZE]).expect("write source");

    let stop = Arc::new(AtomicBool::new(false));
    let writer_stop = Arc::clone(&stop);
    let writer_path = source.clone();
    let writer = thread::spawn(move || {
        let mut file = OpenOptions::new()
            .write(true)
            .open(&writer_path)
            .expect("open source for writing");
        let mut pass = 1u64;
        while !writer_stop.load(Ordering::Relaxed) {
            let block = vec![pass_value(pass); 64 * 1024];
            file.seek(SeekFrom::Start(0)).expect("seek source");
            for _ in 0..(SIZE / block.len()) {
                file.write_all(&block).expect("rewrite source");
            }
            pass += 1;
            thread::yield_now();
        }
    });

    for _ in 0..8 {
        match vault.put_blob_from_file(&source) {
            Ok(id) => {
                let bytes = vault
                    .read_object(ObjectKind::Blob, id)
                    .expect("read captured blob");
                assert_is_a_state_the_file_had(&bytes);
            }
            Err(Error::UnstableFile { .. }) => {}
            Err(error) => panic!("unexpected capture error: {error}"),
        }
    }

    stop.store(true, Ordering::Relaxed);
    writer.join().expect("join writer");
}

#[test]
fn scan_report_lists_large_files_skipped_by_policy() {
    let temp = tempfile::tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("small.txt"), b"abc").expect("write small");
    fs::write(workspace.join("large.bin"), b"0123456789").expect("write large");
    let policy = ScanPolicy {
        max_file_bytes: Some(4),
        ..ScanPolicy::checkpoint()
    };
    let report = scan_workspace_report(&workspace, &policy).expect("scan report");
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].relative_path(), Path::new("small.txt"));
    assert_eq!(report.skipped_large_files, vec![PathBuf::from("large.bin")]);
    let full = scan_workspace(&workspace, &ScanPolicy::checkpoint()).expect("full scan");
    assert_eq!(full.len(), 2);
}

#[cfg(unix)]
#[test]
fn scan_rejects_special_files() {
    let temp = tempdir().expect("temp dir");
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).expect("create workspace");
    fs::write(root.join("a.txt"), b"a").expect("write a");
    let status = Command::new("mkfifo")
        .arg(root.join("pipe"))
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo failed");

    let result = scan_workspace(&root, &ScanPolicy::checkpoint());
    assert!(
        matches!(result, Err(Error::UnsupportedFileType { .. })),
        "{result:?}"
    );
}

#[cfg(unix)]
#[test]
fn capture_file_rejects_symlinks_without_storing_the_target() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let target = temp.path().join("target");
    fs::write(&target, b"secret").expect("write target");
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&target, &link).expect("create symlink");
    let mut cache = StatCache::new();

    let result = capture_file(&vault, &link, &mut cache);
    assert!(
        matches!(result, Err(Error::NotRegularFile { .. })),
        "{result:?}"
    );
    assert!(
        !vault
            .object_path(ObjectKind::Blob, ObjectId::from_content(b"secret"))
            .is_file()
    );
}

#[test]
fn capture_file_rejects_directories() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let dir = temp.path().join("dir");
    fs::create_dir_all(&dir).expect("create dir");
    let mut cache = StatCache::new();

    let result = capture_file(&vault, &dir, &mut cache);
    assert!(
        matches!(result, Err(Error::NotRegularFile { .. })),
        "{result:?}"
    );
}
