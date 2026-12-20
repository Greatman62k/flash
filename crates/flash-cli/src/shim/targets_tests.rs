use std::ffi::OsString;
use std::fs;

use super::{
    OptionOrder, TargetKind, mv_targets, normalize_absolute, resolve_entry_path, rm_targets,
    target_paths, targets_affect_workspace,
};

fn canonical_root(temp: &tempfile::TempDir) -> std::path::PathBuf {
    // macOS `/var` is a symlink to `/private/var`, so a raw `temp.path()` does
    // not match the paths `resolve_*` canonicalizes.
    fs::canonicalize(temp.path()).expect("canonical temp dir")
}

#[test]
fn rm_target_paths_from_an_external_cwd_resolve_into_enrolled_workspace() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");
    let target = workspace.join("file.txt");

    let resolved = resolve_entry_path(&outside, target.as_os_str());
    let targets = [super::TargetPath {
        path: resolved,
        kind: TargetKind::RemovedOrMoved,
    }];
    assert!(targets_affect_workspace(&targets, &workspace));
}

#[cfg(unix)]
#[test]
fn rm_target_resolution_preserves_a_symlink_entry_inside_the_workspace() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");
    let link = workspace.join("external-link");
    symlink(outside.join("target"), &link).expect("create link");

    let resolved = resolve_entry_path(&outside, link.as_os_str());
    assert!(resolved.starts_with(&workspace));
    assert_eq!(
        resolved.file_name(),
        Some(std::ffi::OsStr::new("external-link"))
    );
}

#[test]
fn mv_source_and_target_directory_destinations_are_resolved() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");
    let source = outside.join("repo");

    // Moving an external source into the workspace parent would target the
    // workspace itself because the source basename is `repo`.
    let into_parent = mv_targets(
        &outside,
        &[
            OsString::from(source.as_os_str()),
            OsString::from(workspace.parent().expect("workspace parent").as_os_str()),
        ],
        OptionOrder::Anywhere,
    );
    assert!(targets_affect_workspace(&into_parent, &workspace));

    // An unrelated basename placed in the same parent does not touch the
    // workspace and must not trigger an unnecessary checkpoint.
    let unrelated_source = outside.join("other");
    let unrelated = mv_targets(
        &outside,
        &[
            OsString::from(unrelated_source.as_os_str()),
            OsString::from(workspace.parent().expect("workspace parent").as_os_str()),
        ],
        OptionOrder::Anywhere,
    );
    assert!(!targets_affect_workspace(&unrelated, &workspace));

    // GNU `mv -t DIR SOURCE` writes the source basename below DIR.
    let target_dir = workspace.join("nested");
    let target_directory = mv_targets(
        &outside,
        &[
            OsString::from("-t"),
            OsString::from(target_dir.as_os_str()),
            OsString::from("source.txt"),
        ],
        OptionOrder::Anywhere,
    );
    assert!(targets_affect_workspace(&target_directory, &workspace));
}

#[test]
fn mv_accepts_the_attached_long_target_directory_option() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    let target_dir = workspace.join("nested");
    fs::create_dir_all(&target_dir).expect("create target directory");
    fs::create_dir_all(&outside).expect("create outside");
    let option = format!("--target-directory={}", target_dir.display());
    let targets = mv_targets(
        &outside,
        &[OsString::from(option), OsString::from("source.txt")],
        OptionOrder::Anywhere,
    );
    assert!(targets_affect_workspace(&targets, &workspace));
}

#[test]
fn mv_combined_target_directory_short_option_is_not_missed() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");
    let target_dir = workspace.join("nested");
    let targets = mv_targets(
        &outside,
        &[
            OsString::from("-vt"),
            OsString::from(target_dir.as_os_str()),
            OsString::from("source.txt"),
        ],
        OptionOrder::Anywhere,
    );
    assert!(targets_affect_workspace(&targets, &workspace));
}

#[test]
fn removing_an_ancestor_of_an_enrolled_workspace_is_detected() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("parent").join("repo");
    let parent = workspace.parent().expect("workspace parent");
    fs::create_dir_all(&workspace).expect("create workspace");
    let targets = [super::TargetPath {
        path: normalize_absolute(parent),
        kind: TargetKind::RemovedOrMoved,
    }];
    assert!(targets_affect_workspace(&targets, &workspace));
}

#[test]
fn destination_paths_are_not_treated_as_deleting_their_ancestors() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("parent").join("repo");
    let parent = workspace.parent().expect("workspace parent");
    fs::create_dir_all(&workspace).expect("create workspace");
    let targets = [super::TargetPath {
        path: normalize_absolute(parent),
        kind: TargetKind::Destination,
    }];
    assert!(!targets_affect_workspace(&targets, &workspace));
}

#[test]
fn paths_with_parent_components_are_normalized() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    fs::create_dir_all(&workspace).expect("create workspace");
    let path = workspace.join("nested").join("..").join("file.txt");
    let normalized = normalize_absolute(&path);
    assert_eq!(normalized, workspace.join("file.txt"));
    assert!(normalized.starts_with(&workspace));
    assert!(normalized.is_absolute());
}

#[test]
fn rm_treats_a_lone_dash_as_a_path_operand() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    fs::create_dir_all(&workspace).expect("create workspace");
    let target = workspace.join("-");
    fs::write(&target, b"dash filename").expect("write dash filename");

    let targets = rm_targets(&workspace, &[OsString::from("-")], OptionOrder::Anywhere);
    assert!(targets_affect_workspace(&targets, &workspace));
}

#[cfg(unix)]
#[test]
fn non_utf8_option_like_arguments_fail_closed() {
    use std::os::unix::ffi::OsStringExt;

    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");
    let mut option = b"--target-directory=".to_vec();
    option.extend_from_slice(workspace.as_os_str().as_encoded_bytes());
    option.push(0xff);
    let args = [OsString::from_vec(option), OsString::from("source.txt")];

    let targets = target_paths("mv", &outside, &args, OptionOrder::Anywhere);
    assert!(targets_affect_workspace(&targets, &workspace));
}

#[cfg(unix)]
#[test]
fn non_utf8_dash_filename_after_separator_is_treated_as_a_path() {
    use std::os::unix::ffi::OsStringExt;

    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");
    // No file is created: macOS refuses non-UTF-8 file names, and resolving
    // an operand does not require it to exist.
    let filename = OsString::from_vec(vec![b'-', 0xff]);

    let targets = target_paths(
        "rm",
        &outside,
        &[OsString::from("--"), filename],
        OptionOrder::Anywhere,
    );
    assert!(!targets_affect_workspace(&targets, &workspace));
}

#[test]
fn mv_short_options_consume_their_arguments_in_option_order() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");
    let source = outside.join("source.txt");
    let destination = workspace.join("destination.txt");

    // In `-vSt~`, S consumes the suffix `t~`; the `t` inside the suffix
    // is not a target-directory option. The actual destination is argv[2].
    let targets = mv_targets(
        &outside,
        &[
            OsString::from("-vSt~"),
            OsString::from(source.as_os_str()),
            OsString::from(destination.as_os_str()),
        ],
        OptionOrder::Anywhere,
    );
    assert!(targets_affect_workspace(&targets, &workspace));
}

#[test]
fn unrecognized_mv_options_checkpoint_every_workspace() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");

    for option in ["--bogus-option", "--s", "-Q"] {
        let targets = target_paths(
            "mv",
            &outside,
            &[
                OsString::from(option),
                OsString::from("source.txt"),
                OsString::from("destination.txt"),
            ],
            OptionOrder::Anywhere,
        );
        assert!(targets_affect_workspace(&targets, &workspace), "{option}");
    }
}

#[test]
fn mv_options_that_are_not_target_directory_do_not_hide_the_destination() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = canonical_root(&temp);
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");
    let source = outside.join("source.txt");
    let destination = workspace.join("destination.txt");

    let targets = target_paths(
        "mv",
        &outside,
        &[
            OsString::from("--interactive"),
            OsString::from("--update=none"),
            OsString::from(source.as_os_str()),
            OsString::from(destination.as_os_str()),
        ],
        OptionOrder::Anywhere,
    );
    assert!(targets_affect_workspace(&targets, &workspace));
}

#[cfg(unix)]
mod trailing_slash {
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::super::{OptionOrder, target_paths, targets_affect_workspace};

    struct Layout {
        _temp: tempfile::TempDir,
        workspace: std::path::PathBuf,
        outside: std::path::PathBuf,
    }

    /// `outside/link` is a symlink to the enrolled directory `repo/dir`.
    fn layout() -> Layout {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = fs::canonicalize(temp.path()).expect("canonical temp dir");
        let workspace = root.join("repo");
        let outside = root.join("outside");
        fs::create_dir_all(workspace.join("dir")).expect("create enrolled directory");
        fs::create_dir_all(&outside).expect("create outside");
        symlink(workspace.join("dir"), outside.join("link")).expect("create link");
        Layout {
            _temp: temp,
            workspace,
            outside,
        }
    }

    fn affects(layout: &Layout, tool: &str, args: &[&str]) -> bool {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let targets = target_paths(tool, &layout.outside, &args, OptionOrder::Anywhere);
        targets_affect_workspace(&targets, &layout.workspace)
    }

    #[test]
    fn rm_follows_a_symlink_operand_that_ends_in_a_slash() {
        let layout = layout();
        assert!(affects(&layout, "rm", &["-rf", "link/"]));
        assert!(affects(&layout, "rm", &["-rf", "link//"]));
        assert!(affects(&layout, "rm", &["-rf", "link/."]));
        assert!(affects(&layout, "rm", &["-rf", "./link/"]));
        let absolute = format!("{}/", layout.outside.join("link").display());
        assert!(affects(&layout, "rm", &["-rf", &absolute]));
    }

    #[test]
    fn rm_of_the_symlink_without_a_slash_only_touches_the_link() {
        let layout = layout();
        assert!(!affects(&layout, "rm", &["-f", "link"]));
        assert!(!affects(&layout, "rm", &["-f", "./link"]));
    }

    #[test]
    fn mv_follows_a_symlink_source_that_ends_in_a_slash() {
        let layout = layout();
        assert!(affects(&layout, "mv", &["link/", "elsewhere"]));
        assert!(!affects(&layout, "mv", &["link", "elsewhere"]));
    }

    #[test]
    fn mv_into_a_symlinked_directory_is_detected_with_or_without_a_slash() {
        let layout = layout();
        assert!(affects(&layout, "mv", &["source.txt", "link/"]));
        assert!(affects(&layout, "mv", &["source.txt", "link"]));
        assert!(affects(
            &layout,
            "mv",
            &["--target-dir=link/", "source.txt"]
        ));
    }

    #[test]
    fn an_unrelated_trailing_slash_operand_is_not_flagged() {
        let layout = layout();
        let unrelated = layout.outside.join("plain");
        fs::create_dir_all(&unrelated).expect("create plain directory");
        assert!(!affects(&layout, "rm", &["-rf", "plain/"]));
    }
}
