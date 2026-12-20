use std::ffi::OsString;

use super::*;
use crate::guard::classify::GitConfig;

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

fn refs(list: &[(&str, &str)]) -> RefMap {
    list.iter()
        .map(|(name, oid)| (name.to_string(), oid.to_string()))
        .collect()
}

#[test]
fn only_listed_commands_are_supported_in_a_linked_worktree() {
    for command in [
        "reset",
        "clean",
        "checkout",
        "switch",
        "restore",
        "rm",
        "rebase",
        "merge",
        "pull",
        "cherry-pick",
        "revert",
        "am",
        "commit",
    ] {
        assert!(
            command_is_supported(&args(&[command, "x"]), &GitConfig::new()),
            "{command}"
        );
    }
    for command in [
        "gc",
        "prune",
        "reflog",
        "update-ref",
        "branch",
        "tag",
        "stash",
        "worktree",
        "push",
        "fetch",
        "filter-branch",
        "submodule",
        "config",
        "mv",
        "bisect",
    ] {
        assert!(
            !command_is_supported(&args(&[command, "x"]), &GitConfig::new()),
            "{command}"
        );
    }
    assert!(!command_is_supported(&[], &GitConfig::new()));
}

#[test]
fn global_options_do_not_hide_the_command() {
    let config = GitConfig::new();
    assert!(command_is_supported(
        &args(&["-C", "sub", "reset", "--hard"]),
        &config
    ));
    assert!(!command_is_supported(&args(&["-c", "x=y", "gc"]), &config));
    // An option value that looks like a supported command is not the command.
    assert!(!command_is_supported(
        &args(&["-C", "reset", "gc"]),
        &config
    ));
}

#[test]
fn a_paired_label_is_recognised_by_its_suffix_only() {
    assert!(is_paired_label(Some("guard: git reset --hard [paired]")));
    assert!(!is_paired_label(Some("guard: git reset --hard")));
    assert!(!is_paired_label(Some("[paired] guard: git reset")));
    assert!(!is_paired_label(None));
}

#[test]
fn ref_plan_reverses_a_moved_created_and_deleted_branch() {
    let before = refs(&[("refs/heads/a", "1"), ("refs/heads/gone", "9")]);
    let after = refs(&[("refs/heads/a", "2"), ("refs/heads/new", "5")]);
    let plan = plan_ref_reverts(&before, &after, &after, None);
    assert!(plan.moved.is_empty());
    assert_eq!(
        plan.reverts,
        vec![
            RefRevert::Move {
                name: "refs/heads/a".into(),
                from: "2".into(),
                to: "1".into()
            },
            RefRevert::Create {
                name: "refs/heads/gone".into(),
                to: "9".into()
            },
            RefRevert::Delete {
                name: "refs/heads/new".into(),
                from: "5".into()
            },
        ]
    );
}

#[test]
fn ref_plan_leaves_unchanged_and_unrelated_branches_alone() {
    let before = refs(&[("refs/heads/a", "1"), ("refs/heads/main", "7")]);
    let after = refs(&[("refs/heads/a", "2"), ("refs/heads/main", "7")]);
    // `main` moved afterwards, but the command never changed it.
    let current = refs(&[("refs/heads/a", "2"), ("refs/heads/main", "8")]);
    let plan = plan_ref_reverts(&before, &after, &current, None);
    assert!(plan.moved.is_empty(), "{plan:?}");
    assert_eq!(plan.reverts.len(), 1);
    assert_eq!(plan.reverts[0].name(), "refs/heads/a");
}

#[test]
fn ref_plan_reports_a_branch_that_moved_since_instead_of_reverting_it() {
    let before = refs(&[("refs/heads/a", "1")]);
    let after = refs(&[("refs/heads/a", "2")]);
    let current = refs(&[("refs/heads/a", "3")]);
    let plan = plan_ref_reverts(&before, &after, &current, None);
    assert!(plan.reverts.is_empty());
    assert_eq!(
        plan.moved,
        vec![(
            "refs/heads/a".to_string(),
            Some("2".into()),
            Some("3".into())
        )]
    );
}

#[test]
fn a_record_survives_a_round_trip_with_and_without_after_values() {
    let temp = tempfile::tempdir().expect("temp dir");
    let main = temp.path().join("main");
    std::fs::create_dir_all(&main).expect("main dir");
    let main = std::fs::canonicalize(main).expect("canonical");
    let vault_root = temp.path().join("vault");
    let id = ObjectId::from_content(b"worktree snapshot");
    let mut record = PairRecord {
        worktree_snapshot: id,
        partner_snapshot: ObjectId::from_content(b"partner snapshot"),
        partner_workspace: main,
        admin_name: "feat".into(),
        command: "git reset --hard HEAD~1".into(),
        time_ms: 42,
        refs_before: refs(&[("refs/heads/feat", "1")]),
        refs_after: None,
        scope: None,
    };
    write(&vault_root, &record).expect("write");
    assert_eq!(read(&vault_root, id).expect("read"), Some(record.clone()));

    finish(&vault_root, id, refs(&[("refs/heads/feat", "2")]), None).expect("finish");
    record.refs_after = Some(refs(&[("refs/heads/feat", "2")]));
    assert_eq!(read(&vault_root, id).expect("read"), Some(record));
}

#[test]
fn a_missing_record_is_none_and_a_damaged_one_is_an_error() {
    let temp = tempfile::tempdir().expect("temp dir");
    let id = ObjectId::from_content(b"snapshot");
    assert_eq!(read(temp.path(), id).expect("read"), None);
    std::fs::create_dir_all(temp.path().join(DIR)).expect("dir");
    std::fs::write(temp.path().join(DIR).join(id.to_hex()), b"{ not json").expect("write");
    assert!(read(temp.path(), id).is_err());
}

#[test]
fn the_admin_path_is_inside_the_main_repositorys_git_directory() {
    let record = PairRecord {
        worktree_snapshot: ObjectId::from_content(b"a"),
        partner_snapshot: ObjectId::from_content(b"b"),
        partner_workspace: PathBuf::from("/m"),
        admin_name: "wt".into(),
        command: String::new(),
        time_ms: 0,
        refs_before: RefMap::new(),
        refs_after: None,
        scope: None,
    };
    assert_eq!(record.admin_path(), PathBuf::from(".git/worktrees/wt"));
}

fn scope(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

#[test]
fn a_change_outside_the_scope_is_not_planned_or_reported_as_moved() {
    // Another worktree reset `beta` while this command ran; this command only
    // ever had `alpha` checked out.
    let before = refs(&[("refs/heads/alpha", "1"), ("refs/heads/beta", "5")]);
    let after = refs(&[("refs/heads/alpha", "2"), ("refs/heads/beta", "4")]);
    let current = refs(&[("refs/heads/alpha", "2"), ("refs/heads/beta", "9")]);
    let alpha = scope(&["refs/heads/alpha"]);

    let plan = plan_ref_reverts(&before, &after, &current, Some(&alpha));
    assert_eq!(plan.moved, Vec::new());
    assert_eq!(plan.reverts.len(), 1);
    assert_eq!(plan.reverts[0].name(), "refs/heads/alpha");

    // Unscoped (an old record) keeps the old, wider reading.
    let wide = plan_ref_reverts(&before, &after, &current, None);
    assert_eq!(wide.moved.len(), 1);
}

#[test]
fn an_empty_scope_reverts_no_branch() {
    let before = refs(&[("refs/heads/a", "1")]);
    let after = refs(&[("refs/heads/a", "2")]);
    let plan = plan_ref_reverts(&before, &after, &after, Some(&[]));
    assert!(plan.reverts.is_empty() && plan.moved.is_empty());
}

#[test]
fn finish_adds_the_branch_head_ended_on_to_the_scope_once() {
    let temp = tempfile::tempdir().expect("temp dir");
    let main = std::fs::canonicalize(temp.path()).expect("canonical");
    let vault_root = temp.path().join("vault");
    let id = ObjectId::from_content(b"scoped");
    let record = PairRecord {
        worktree_snapshot: id,
        partner_snapshot: ObjectId::from_content(b"partner"),
        partner_workspace: main,
        admin_name: "feat".into(),
        command: "git checkout -b topic".into(),
        time_ms: 1,
        refs_before: refs(&[("refs/heads/feat", "1")]),
        refs_after: None,
        scope: Some(scope(&["refs/heads/feat"])),
    };
    write(&vault_root, &record).expect("write");
    let after = refs(&[("refs/heads/feat", "1"), ("refs/heads/topic", "1")]);

    finish(
        &vault_root,
        id,
        after.clone(),
        Some("refs/heads/topic".into()),
    )
    .expect("finish");
    finish(&vault_root, id, after, Some("refs/heads/topic".into())).expect("finish again");
    let read_back = read(&vault_root, id).expect("read").expect("record");
    assert_eq!(
        read_back.scope,
        Some(scope(&["refs/heads/feat", "refs/heads/topic"]))
    );
}

#[test]
fn a_record_without_a_scope_field_reads_as_unscoped() {
    let temp = tempfile::tempdir().expect("temp dir");
    let main = std::fs::canonicalize(temp.path()).expect("canonical");
    let vault_root = temp.path().join("vault");
    let id = ObjectId::from_content(b"old");
    let record = PairRecord {
        worktree_snapshot: id,
        partner_snapshot: ObjectId::from_content(b"partner"),
        partner_workspace: main,
        admin_name: "feat".into(),
        command: String::new(),
        time_ms: 1,
        refs_before: RefMap::new(),
        refs_after: None,
        scope: None,
    };
    write(&vault_root, &record).expect("write");
    let path = vault_root.join(DIR).join(id.to_hex());
    let mut value: Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read file")).expect("json");
    value.as_object_mut().expect("object").remove("scope");
    std::fs::write(&path, serde_json::to_vec(&value).expect("json")).expect("rewrite");
    assert_eq!(
        read(&vault_root, id).expect("read").expect("record").scope,
        None
    );
}

#[test]
fn rebase_update_refs_is_not_supported_in_a_linked_worktree() {
    let config = GitConfig::new();
    assert!(!command_is_supported(
        &args(&["rebase", "--update-refs", "main"]),
        &config
    ));
    assert!(!command_is_supported(
        &args(&["rebase", "--update-refs=true", "main"]),
        &config
    ));
    assert!(!command_is_supported(
        &args(&["rebase", "--update", "main"]),
        &config
    ));
    assert!(!command_is_supported(
        &args(&["pull", "--update-refs", "main"]),
        &config
    ));
    assert!(command_is_supported(&args(&["rebase", "main"]), &config));
}

#[test]
fn recursive_submodule_updates_are_not_supported_in_a_linked_worktree() {
    let config = GitConfig::new();
    for command in ["reset", "checkout", "switch", "restore", "pull"] {
        assert!(
            !command_is_supported(&args(&[command, "--recurse-submodules", "target"]), &config),
            "{command}"
        );
    }
    assert!(command_is_supported(
        &args(&["checkout", "--no-recurse-submodules", "target"]),
        &config
    ));
}

#[test]
fn repository_submodule_recurse_configuration_blocks_recurse_capable_commands() {
    let config =
        GitConfig::from_args_and_env_with(&args(&["-c", "submodule.recurse=true"]), |_| None)
            .expect("parse submodule.recurse");
    assert!(!command_is_supported(
        &args(&["checkout", "target"]),
        &config
    ));
    assert!(!command_is_supported(&args(&["reset", "--hard"]), &config));
}

#[test]
fn rebase_update_refs_configuration_blocks_rebase_in_a_linked_worktree() {
    let config =
        GitConfig::from_args_and_env_with(&args(&["-c", "rebase.updateRefs=true"]), |_| None)
            .expect("parse rebase.updateRefs");
    assert!(!command_is_supported(&args(&["rebase", "main"]), &config));
}
