//! The timeline saves Git history, and restoring from it never rewinds a
//! repository that is still there.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use flash_engine::{
    ObjectId, Vault, WatchConfig, WatcherHandle, history, preview_restore, restore_in_place,
    restore_in_place_filtered,
};
use tempfile::TempDir;

struct Project {
    _temp: TempDir,
    workspace: PathBuf,
    vault: Vault,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn commit(dir: &Path, name: &str) -> String {
    fs::write(dir.join(name), name).expect("write");
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", name]);
    git(dir, &["rev-parse", "HEAD"])
}

fn project() -> Project {
    let temp = TempDir::new().expect("temp dir");
    let workspace = temp.path().join("ws");
    fs::create_dir_all(&workspace).expect("workspace");
    git(&workspace, &["init", "-q"]);
    commit(&workspace, "first.txt");
    let vault = Vault::create(&temp.path().join("vault")).expect("vault");
    Project {
        _temp: temp,
        workspace,
        vault,
    }
}

fn start(project: &Project) -> WatcherHandle {
    let config = WatchConfig {
        debounce: Duration::from_millis(100),
        max_delay: Duration::from_millis(500),
        ..WatchConfig::default()
    };
    WatcherHandle::start(&project.vault, &project.workspace, config).expect("watcher")
}

/// The newest snapshot, once the timeline has stopped producing new ones.
fn settled(vault: &Vault) -> ObjectId {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut last = None;
    let mut since = Instant::now();
    loop {
        let head = vault.read_head().expect("head");
        if head != last {
            last = head;
            since = Instant::now();
        }
        if let Some(id) = head
            && since.elapsed() > Duration::from_millis(1_500)
        {
            return id;
        }
        assert!(Instant::now() < deadline, "the timeline never settled");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn assert_repository(dir: &Path, head: &str) {
    assert_eq!(git(dir, &["rev-parse", "HEAD"]), head);
    git(dir, &["fsck", "--full", "--strict"]);
}

#[test]
fn a_commit_survives_removing_the_git_directory() {
    let project = project();
    let watcher = start(&project);
    settled(&project.vault);
    let second = commit(&project.workspace, "second.txt");
    let saved = settled(&project.vault);
    watcher.stop();

    fs::remove_dir_all(project.workspace.join(".git")).expect("damage");
    restore_in_place(&project.vault, saved, &project.workspace, false).expect("restore");

    assert_repository(&project.workspace, &second);
}

#[test]
fn history_survives_a_repack_then_removal() {
    let project = project();
    let watcher = start(&project);
    settled(&project.vault);
    let second = commit(&project.workspace, "second.txt");
    git(&project.workspace, &["gc", "-q"]);
    let saved = settled(&project.vault);
    watcher.stop();

    fs::remove_dir_all(project.workspace.join(".git")).expect("damage");
    restore_in_place(&project.vault, saved, &project.workspace, false).expect("restore");

    assert_repository(&project.workspace, &second);
}

#[test]
fn a_timeline_restore_does_not_rewind_a_repository_that_is_there() {
    let project = project();
    let watcher = start(&project);
    let old = settled(&project.vault);
    let second = commit(&project.workspace, "second.txt");
    settled(&project.vault);
    watcher.stop();
    fs::write(project.workspace.join("first.txt"), "changed").expect("edit");

    for exact in [false, true] {
        let preview =
            preview_restore(&project.vault, old, &project.workspace, exact).expect("preview");
        assert!(
            preview.changes.iter().all(|c| !c.path.starts_with(".git")),
            "{:?}",
            preview.changes
        );
        restore_in_place(&project.vault, old, &project.workspace, exact).expect("restore");
        assert_repository(&project.workspace, &second);
    }
}

#[test]
fn naming_the_git_directory_restores_it_even_when_present() {
    let project = project();
    let watcher = start(&project);
    settled(&project.vault);
    let second = commit(&project.workspace, "second.txt");
    let saved = settled(&project.vault);
    watcher.stop();
    fs::remove_dir_all(project.workspace.join(".git/objects")).expect("damage");

    restore_in_place_filtered(
        &project.vault,
        saved,
        &project.workspace,
        false,
        &[PathBuf::from(".git")],
    )
    .expect("restore");

    assert_repository(&project.workspace, &second);
}

#[test]
fn a_nested_repository_is_saved_and_not_rewound() {
    let project = project();
    let nested = project.workspace.join("lib");
    fs::create_dir_all(&nested).expect("nested");
    git(&nested, &["init", "-q"]);
    commit(&nested, "a.txt");
    let watcher = start(&project);
    let old = settled(&project.vault);
    let second = commit(&nested, "b.txt");
    let saved = settled(&project.vault);
    watcher.stop();

    restore_in_place(&project.vault, old, &project.workspace, false).expect("restore");
    assert_repository(&nested, &second);

    fs::remove_dir_all(nested.join(".git")).expect("damage");
    restore_in_place(&project.vault, saved, &project.workspace, false).expect("restore");
    assert_repository(&nested, &second);
}

#[test]
fn an_unchanged_repository_adds_no_snapshots() {
    let project = project();
    let watcher = start(&project);
    settled(&project.vault);
    let count = history(&project.vault).expect("history").len();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(history(&project.vault).expect("history").len(), count);
    watcher.stop();
}

#[test]
fn a_partly_deleted_repository_counts_as_missing() {
    let project = project();
    let watcher = start(&project);
    settled(&project.vault);
    let second = commit(&project.workspace, "second.txt");
    let saved = settled(&project.vault);
    watcher.stop();
    fs::remove_file(project.workspace.join(".git/HEAD")).expect("damage");
    fs::remove_dir_all(project.workspace.join(".git/objects")).expect("damage");

    restore_in_place(&project.vault, saved, &project.workspace, false).expect("restore");

    assert_repository(&project.workspace, &second);
}
