use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

use tempfile::TempDir;

use super::*;

struct Place {
    temp: TempDir,
    base: PathBuf,
    vault: Vault,
}

fn place() -> Place {
    let temp = TempDir::new().expect("temp");
    let base = temp.path().join("home");
    fs::create_dir_all(base.join("docs")).expect("base");
    fs::write(base.join("notes.txt"), "one").expect("write");
    fs::write(base.join("docs/plan.md"), "plan").expect("write");
    fs::write(base.join("untouched"), "other").expect("write");
    let vault = Vault::create(&temp.path().join("vault")).expect("vault");
    Place { temp, base, vault }
}

fn paths(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(PathBuf::from).collect()
}

fn keep(place: &Place, names: &[&str]) -> KeptSet {
    keep_files(&place.vault, &place.base, &paths(names), "test").expect("keep")
}

fn back(place: &Place, set: &KeptSet) -> PutBack {
    let files = kept_files(&place.vault, set.snapshot.expect("snapshot")).expect("list");
    put_back(&place.vault, &place.base, &files).expect("put back")
}

#[test]
fn deleted_and_changed_files_come_back_and_nothing_else_is_touched() {
    let place = place();
    let set = keep(&place, &["notes.txt", "docs/plan.md"]);
    fs::write(place.base.join("notes.txt"), "two").expect("change");
    fs::remove_dir_all(place.base.join("docs")).expect("delete");
    fs::write(place.base.join("new.txt"), "new").expect("new");

    let done = back(&place, &set);

    assert_eq!(done.written.len(), 2, "{done:?}");
    let read = |name: &str| fs::read_to_string(place.base.join(name)).expect("read");
    assert_eq!(read("notes.txt"), "one");
    assert_eq!(read("docs/plan.md"), "plan");
    assert_eq!(read("new.txt"), "new");
    assert_eq!(read("untouched"), "other");
    // What was overwritten can itself be put back.
    let safety = kept_files(&place.vault, done.safety.expect("safety")).expect("list");
    put_back(&place.vault, &place.base, &safety).expect("undo");
    assert_eq!(read("notes.txt"), "two");
}

#[test]
fn modes_and_links_are_kept() {
    let place = place();
    let tool = place.base.join("tool");
    fs::write(&tool, "#!/bin/sh\n").expect("write");
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).expect("mode");
    symlink("notes.txt", place.base.join("link")).expect("link");
    let set = keep(&place, &["tool", "link"]);
    fs::remove_file(&tool).expect("delete");
    fs::remove_file(place.base.join("link")).expect("delete");

    back(&place, &set);

    let mode = fs::metadata(&tool).expect("stat").permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    let to = fs::read_link(place.base.join("link")).expect("link");
    assert_eq!(to, PathBuf::from("notes.txt"));
}

#[test]
fn an_unchanged_save_adds_no_snapshot() {
    let place = place();
    let first = keep(&place, &["notes.txt"]).snapshot;
    assert_eq!(keep(&place, &["notes.txt"]).snapshot, first);
    fs::write(place.base.join("notes.txt"), "two").expect("change");
    assert_ne!(keep(&place, &["notes.txt"]).snapshot, first);
}

#[test]
fn a_file_that_cannot_be_saved_is_reported() {
    let place = place();
    let set = keep(&place, &["notes.txt", "docs", "missing"]);
    assert_eq!(set.kept, paths(&["notes.txt"]));
    assert_eq!(set.unreadable.len(), 2, "{set:?}");
    assert!(keep(&place, &["missing"]).snapshot.is_none());
}

#[test]
fn a_folder_that_became_a_link_is_not_written_through() {
    let place = place();
    let set = keep(&place, &["docs/plan.md"]);
    let elsewhere = place.temp.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("dir");
    fs::remove_dir_all(place.base.join("docs")).expect("delete");
    symlink(&elsewhere, place.base.join("docs")).expect("link");

    let done = back(&place, &set);

    assert_eq!(done.refused.len(), 1, "{done:?}");
    assert!(!elsewhere.join("plan.md").exists());
}

#[test]
fn a_folder_in_the_way_is_left_alone() {
    let place = place();
    let set = keep(&place, &["notes.txt"]);
    fs::remove_file(place.base.join("notes.txt")).expect("delete");
    fs::create_dir_all(place.base.join("notes.txt/inner")).expect("dir");

    let done = back(&place, &set);

    assert_eq!(done.refused.len(), 1, "{done:?}");
    assert!(place.base.join("notes.txt/inner").is_dir());
}

#[test]
fn a_removed_folder_comes_back_with_its_mode() {
    let place = place();
    let folder = place.base.join("docs");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).expect("mode");
    let set = keep(&place, &["docs/plan.md"]);
    fs::remove_dir_all(&folder).expect("delete");

    back(&place, &set);

    let mode = fs::metadata(&folder).expect("stat").permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn copies_survive_garbage_collection() {
    let place = place();
    let set = keep(&place, &["notes.txt"]);
    let week_later = crate::vault::cache::now_ms() + 7 * 24 * 60 * 60 * 1000;
    crate::collect_garbage(&place.vault, week_later, 0).expect("collect");
    fs::remove_file(place.base.join("notes.txt")).expect("delete");

    assert_eq!(back(&place, &set).written, paths(&["notes.txt"]));
}
