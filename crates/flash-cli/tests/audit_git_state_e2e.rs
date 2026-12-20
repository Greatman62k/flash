mod common;

use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;

use common::{machine, stderr, stdout};

#[test]
fn external_git_index_file_is_blocked_before_it_can_be_overwritten() {
    let m = machine();
    let index = m.temp.path().join("alternate-index");
    let git_with_index = |args: &[&str]| {
        std::process::Command::new(common::find_git())
            .current_dir(&m.workspace)
            .env_clear()
            .env("HOME", m.temp.path())
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_INDEX_FILE", &index)
            .args(args)
            .output()
            .expect("run real Git with alternate index")
    };
    let read_tree = git_with_index(&["read-tree", "HEAD"]);
    assert!(read_tree.status.success(), "{}", stderr(&read_tree));
    fs::write(m.workspace.join("tracked.txt"), b"staged in external index").expect("modify file");
    let add = git_with_index(&["add", "tracked.txt"]);
    assert!(add.status.success(), "{}", stderr(&add));
    fs::write(m.workspace.join("tracked.txt"), b"tracked").expect("restore worktree file");
    let before = git_with_index(&["diff", "--cached", "--name-only"]);
    assert!(stdout(&before).contains("tracked.txt"));

    let reset = std::process::Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FLASH_TRUST_DIR", &m.home)
        .env("GIT_INDEX_FILE", &index)
        .args(["reset", "--hard"])
        .output()
        .expect("run guarded reset");
    eprintln!(
        "ALTERNATE INDEX RESET: success={} stderr={}",
        reset.status.success(),
        stderr(&reset)
    );
    assert!(!reset.status.success(), "external index must be blocked");
    assert!(
        stderr(&reset).contains("GIT_INDEX_FILE points outside Flash's checkpoint coverage"),
        "{}",
        stderr(&reset)
    );
    let after_reset = git_with_index(&["diff", "--cached", "--name-only"]);
    assert!(
        stdout(&after_reset).contains("tracked.txt"),
        "blocked reset modified the external index"
    );
}

#[test]
fn external_git_object_directory_blocks_gc_before_it_can_delete_untracked_objects() {
    use std::io::Write;
    use std::process::Stdio;

    let m = machine();
    let external_objects = m.temp.path().join("external-objects");
    fs::create_dir_all(&external_objects).expect("create external object directory");
    let in_repo_objects = m.workspace.join(".git/objects");
    let mut hash = std::process::Command::new(common::find_git())
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OBJECT_DIRECTORY", &external_objects)
        .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &in_repo_objects)
        .args(["hash-object", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start hash-object");
    hash.stdin
        .take()
        .expect("hash-object stdin")
        .write_all(b"important external loose object")
        .expect("write object content");
    let hashed = hash.wait_with_output().expect("finish hash-object");
    assert!(hashed.status.success(), "{}", stderr(&hashed));
    let oid = stdout(&hashed).trim().to_string();
    let loose_object = external_objects.join(&oid[..2]).join(&oid[2..]);
    assert!(
        loose_object.is_file(),
        "external loose object was not written"
    );

    let gc = std::process::Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FLASH_TRUST_DIR", &m.home)
        .env("GIT_OBJECT_DIRECTORY", &external_objects)
        .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &in_repo_objects)
        .args(["gc", "--prune=now"])
        .output()
        .expect("run guarded gc");
    eprintln!(
        "EXTERNAL OBJECT GC: success={} stderr={}",
        gc.status.success(),
        stderr(&gc)
    );
    assert!(
        !gc.status.success(),
        "external object directory must be blocked"
    );
    assert!(
        stderr(&gc).contains("GIT_OBJECT_DIRECTORY points outside Flash's checkpoint coverage"),
        "{}",
        stderr(&gc)
    );
    assert!(
        loose_object.is_file(),
        "blocked gc deleted an object from the external object directory"
    );
}

#[test]
fn project_local_alternate_index_is_covered_by_the_checkpoint() {
    let m = machine();
    let index = m.workspace.join(".git/flash-alternate-index");
    let git_with_index = |args: &[&str]| {
        std::process::Command::new(common::find_git())
            .current_dir(&m.workspace)
            .env_clear()
            .env("HOME", m.temp.path())
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_INDEX_FILE", &index)
            .args(args)
            .output()
            .expect("run real Git with in-project alternate index")
    };
    let read_tree = git_with_index(&["read-tree", "HEAD"]);
    assert!(read_tree.status.success(), "{}", stderr(&read_tree));
    fs::write(m.workspace.join("tracked.txt"), b"alternate staged version").expect("modify file");
    let add = git_with_index(&["add", "tracked.txt"]);
    assert!(add.status.success(), "{}", stderr(&add));
    fs::write(m.workspace.join("tracked.txt"), b"tracked").expect("restore worktree file");
    let before = git_with_index(&["diff", "--cached", "--name-only"]);
    assert!(stdout(&before).contains("tracked.txt"));

    let reset = std::process::Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FLASH_TRUST_DIR", &m.home)
        .env("GIT_INDEX_FILE", &index)
        .args(["reset", "--hard"])
        .output()
        .expect("run guarded reset with covered alternate index");
    assert!(reset.status.success(), "{}", stderr(&reset));
    let after_reset = git_with_index(&["diff", "--cached", "--name-only"]);
    assert!(stdout(&after_reset).is_empty());

    let undo = m.flash("none", &["undo", "--yes"]);
    assert!(undo.status.success(), "{}", stderr(&undo));
    let after_undo = git_with_index(&["diff", "--cached", "--name-only"]);
    assert!(
        stdout(&after_undo).contains("tracked.txt"),
        "in-project alternate index was not restored"
    );
}

#[test]
fn paired_common_git_directory_alternate_index_is_blocked_before_mutation() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    let common_raw = common::linked::git_out(&wt, &["rev-parse", "--git-common-dir"]);
    let common_path = PathBuf::from(common_raw.trim());
    let common_dir = if common_path.is_absolute() {
        common_path
    } else {
        fs::canonicalize(wt.join(common_path)).expect("resolve common Git directory")
    };
    let index = common_dir.join("flash-paired-alternate-index");
    let git_with_index = |args: &[&str]| {
        std::process::Command::new(common::find_git())
            .current_dir(&wt)
            .env_clear()
            .env("HOME", m.temp.path())
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_INDEX_FILE", &index)
            .args(args)
            .output()
            .expect("run real Git with common-dir alternate index")
    };
    let read_tree = git_with_index(&["read-tree", "HEAD"]);
    assert!(read_tree.status.success(), "{}", stderr(&read_tree));
    fs::write(wt.join("tracked.txt"), b"staged in shared alternate index").expect("modify file");
    let add = git_with_index(&["add", "tracked.txt"]);
    assert!(add.status.success(), "{}", stderr(&add));
    fs::write(wt.join("tracked.txt"), b"tracked").expect("restore worktree file");
    let before = git_with_index(&["diff", "--cached", "--name-only"]);
    assert!(stdout(&before).contains("tracked.txt"));

    let reset = std::process::Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(&wt)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FLASH_TRUST_DIR", &m.home)
        .env("GIT_INDEX_FILE", &index)
        .args(["reset", "--hard"])
        .output()
        .expect("run guarded reset with common-dir index");
    assert!(
        !reset.status.success(),
        "common-dir alternate index must be blocked"
    );
    assert!(
        stderr(&reset).contains("GIT_INDEX_FILE points outside Flash's checkpoint coverage"),
        "{}",
        stderr(&reset)
    );
    let after_reset = git_with_index(&["diff", "--cached", "--name-only"]);
    assert!(
        stdout(&after_reset).contains("tracked.txt"),
        "blocked reset modified the common-dir alternate index"
    );
}
