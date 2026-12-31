//! What has been lost since a snapshot.

use std::fs;
use std::path::{Path, PathBuf};

use flash_engine::{Loss, Removal, SnapshotKind, Vault, checkpoint, removals_since};

type Outcome = Result<(), Box<dyn std::error::Error>>;

struct Project {
    _temp: tempfile::TempDir,
    root: PathBuf,
    vault: Vault,
}

fn project(files: &[(&str, &[u8])]) -> Result<Project, Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("work");
    fs::create_dir(&root)?;
    for (name, content) in files {
        write(&root, name, content)?;
    }
    let vault = Vault::create(&temp.path().join("vault"))?;
    Ok(Project {
        _temp: temp,
        root,
        vault,
    })
}

fn write(root: &Path, name: &str, content: &[u8]) -> std::io::Result<()> {
    let path = root.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)
}

fn after(
    project: &Project,
    change: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<Vec<Removal>, Box<dyn std::error::Error>> {
    let id = checkpoint(&project.vault, &project.root, SnapshotKind::Manual, None)?;
    change(&project.root)?;
    Ok(removals_since(&project.vault, id, &project.root)?)
}

fn removal(path: &str, loss: Loss) -> Removal {
    Removal {
        path: path.into(),
        loss,
    }
}

#[test]
fn deleted_and_moved_files_are_told_apart() -> Outcome {
    let project = project(&[("gone.txt", b"a\n"), ("src/old.rs", b"fn main() {}\n")])?;
    let found = after(&project, |root| {
        fs::remove_file(root.join("gone.txt"))?;
        fs::create_dir(root.join("lib"))?;
        fs::rename(root.join("src/old.rs"), root.join("lib/new.rs"))
    })?;
    assert_eq!(
        found,
        [
            removal("gone.txt", Loss::Deleted),
            removal("src/old.rs", Loss::Moved("lib/new.rs".into())),
        ]
    );
    Ok(())
}

#[test]
fn cut_lines_are_reported_and_pure_additions_are_not() -> Outcome {
    let project = project(&[("cut.txt", b"one\ntwo\nthree\n"), ("grown.txt", b"one\n")])?;
    let found = after(&project, |root| {
        write(root, "cut.txt", b"one\nthree\n")?;
        write(root, "grown.txt", b"one\ntwo\n")?;
        write(root, "new.txt", b"new\n")
    })?;
    let loss = Loss::Lines {
        removed: vec!["two".to_owned()],
        added: 0,
    };
    assert_eq!(found, [removal("cut.txt", loss)]);
    Ok(())
}

#[test]
fn a_changed_binary_is_reported_without_a_line_diff() -> Outcome {
    let project = project(&[("data.bin", b"\0\x01\x02")])?;
    let found = after(&project, |root| write(root, "data.bin", b"\0\x09"))?;
    assert_eq!(found, [removal("data.bin", Loss::Rewritten)]);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_permission_only_change_is_reported() -> Outcome {
    use std::os::unix::fs::PermissionsExt;

    let project = project(&[("script.sh", b"#!/bin/sh\necho ok\n")])?;
    let path = project.root.join("script.sh");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    let found = after(&project, |root| {
        fs::set_permissions(root.join("script.sh"), fs::Permissions::from_mode(0o644))
    })?;

    assert_eq!(
        found.len(),
        1,
        "permission loss was not reported: {found:?}"
    );
    assert_eq!(found[0].path, Path::new("script.sh"));
    assert_eq!(
        found[0].loss,
        Loss::PermissionsChanged {
            saved: 0o755,
            current: 0o644,
        }
    );
    Ok(())
}

#[test]
fn a_folder_swapped_for_a_link_counts_as_deleted() -> Outcome {
    let project = project(&[("dir/file.txt", b"keep\n")])?;
    let outside = tempfile::tempdir()?;
    fs::write(outside.path().join("file.txt"), b"keep\n")?;
    let found = after(&project, |root| {
        fs::remove_dir_all(root.join("dir"))?;
        std::os::unix::fs::symlink(outside.path(), root.join("dir"))
    })?;
    assert!(found.contains(&removal("dir/file.txt", Loss::Deleted)));
    Ok(())
}
