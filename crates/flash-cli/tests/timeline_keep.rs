#![forbid(unsafe_code)]

//! Which files inside `build/`, `dist/` and `target/` the timeline is told to
//! keep: everything Git tracks or would offer to add, and no ignored output.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::project::timeline_keep_files;
use tempfile::tempdir;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?}");
}

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, content).expect("write");
}

#[test]
fn untracked_files_git_does_not_ignore_are_kept_and_ignored_output_is_not() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("ws");
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&workspace).expect("workspace");
    fs::create_dir_all(&home).expect("home");
    git(&workspace, &["init", "-q"]);
    write(&workspace, ".gitignore", "target/\nbuild/out/\n*.log\n");
    write(&workspace, "build/tracked.rs", "tracked");
    git(&workspace, &["add", ".gitignore", "build/tracked.rs"]);
    for path in [
        "build/new.rs",
        "packages/app/dist/deep/page.js",
        "build/with space\nand newline",
        "build/out/object.o",
        "build/debug.log",
        "target/debug/binary",
        "src/outside.rs",
    ] {
        write(&workspace, path, "x");
    }

    let kept = timeline_keep_files(&home, &workspace).expect("list");

    for path in [
        "build/tracked.rs",
        "build/new.rs",
        "packages/app/dist/deep/page.js",
        "build/with space\nand newline",
    ] {
        assert!(kept.contains(&PathBuf::from(path)), "{path}: {kept:?}");
    }
    for path in [
        "build/out/object.o",
        "build/debug.log",
        "target/debug/binary",
        // Outside the skipped folders every file is saved without being listed.
        "src/outside.rs",
    ] {
        assert!(!kept.contains(&PathBuf::from(path)), "{path}: {kept:?}");
    }
}
