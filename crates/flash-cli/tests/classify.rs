#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::ffi::OsString;

use flash_cli::guard::classify::{
    AliasMap, Classification, CommandSet, Decision, GitConfig, Resolution, classify_with,
    command_line_aliases_with_env, effective_working_dir, resolve_invocation,
    worktree_add_target_resolved, worktree_remove_target,
};

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

/// `classify` with no ambient environment, so these tests do not depend on the
/// `EDITOR`, `PAGER` or `GIT_*` variables of whoever runs them.
fn classify_clean(args: &[OsString], aliases: &AliasMap) -> Classification {
    let config = GitConfig::from_args_and_env_with(args, |_| None).expect("config");
    classify_with(args, aliases, &config, &CommandSet::static_set())
}

fn classify_args(values: &[&str]) -> Decision {
    classify_clean(&args(values), &AliasMap::new()).decision
}

#[test]
fn guarded_commands_are_guarded() {
    let cases: &[&[&str]] = &[
        &["reset", "--hard"],
        &["clean", "-fdx"],
        &["checkout", "--", "."],
        &["switch", "main"],
        &["restore", "."],
        &["rm", "file"],
        &["mv", "-f", "a", "b"],
        &["stash"],
        &["stash", "push"],
        &["rebase", "main"],
        &["merge", "feature"],
        &["pull"],
        &["cherry-pick", "abc"],
        &["revert", "abc"],
        &["am", "patch"],
        &["apply", "patch"],
        &["commit", "--amend"],
        &["branch", "-d", "old"],
        &["branch", "-D", "old"],
        &["branch", "-f", "old", "new"],
        &["branch", "-M", "old"],
        &["tag", "-d", "v1"],
        &["tag", "-f", "v1"],
        &["reflog", "expire", "--all"],
        &["reflog", "delete", "HEAD@{1}"],
        &["gc"],
        &["prune"],
        &["filter-branch"],
        &["filter-repo"],
        &["update-ref", "refs/heads/main", "abc"],
        &["read-tree", "HEAD"],
        &["checkout-index", "-a"],
        &["worktree", "add", "--detach", "../wt"],
        &["verify-commit", "HEAD"],
        &["verify-tag", "v1"],
        &["show", "--show-signature", "HEAD"],
        &["push", "--signed", "origin", "main"],
        &["log", "--show-signature", "HEAD"],
        &["log", "--format=%G?", "HEAD"],
        &["worktree", "remove", "../wt"],
        &["worktree", "remove", "--force", "../wt"],
        &["submodule", "update"],
        &["submodule", "deinit"],
        &["submodule", "foreach", "true"],
        &["submodule--helper", "update"],
        &["checkout--worker"],
        &["difftool"],
        &["branch", "-C", "old", "new"],
        &["sparse-checkout"],
        &["sparse-checkout", "set", "src"],
        &["sparse-checkout", "add", "src"],
        &["sparse-checkout", "disable"],
        &["sparse-checkout", "clean"],
        &["merge-file", "a", "b", "c"],
        &["bisect", "start"],
        &["bisect", "run", "true"],
        &["bisect", "reset"],
        &["symbolic-ref", "HEAD", "refs/heads/main"],
        &["symbolic-ref", "-d", "HEAD"],
        &["symbolic-ref", "--delete", "HEAD"],
        &["update-index", "--add", "file"],
        &["repack", "-a", "-d"],
        &["maintenance", "run"],
        &["remote", "remove", "origin"],
        &["remote", "rm", "origin"],
        &["remote", "prune", "origin"],
        &["fetch", "--prune"],
        &["fetch", "-p"],
        &["fetch", "--prune-tags"],
        &["fetch", "-P"],
        &["fetch", "--force"],
        &["fetch", "-f"],
        &["fetch", "origin", "+main:backup"],
        &["fetch", "+main:backup"],
        &["fetch", "origin", "main"],
        &["fetch", "origin", "main:backup"],
        &["fetch", "origin", "+refs/heads/main:refs/heads/backup"],
        &["notes", "remove", "HEAD"],
        &["notes", "prune"],
        &["replace", "abc", "def"],
        &["replace", "-l"],
        &["fast-import"],
        &["for-each-repo", "--config=flash.repos", "status"],
        &["hook", "run", "pre-commit"],
        &["merge-index", "-a"],
        &["merge-recursive", "HEAD", "main"],
        &["merge-ours", "HEAD"],
        &["commit", "--am"],
        &["commit"],
        &["commit", "--edit", "-m", "message"],
        &["commit", "-c", "HEAD"],
        &["branch", "--del", "old"],
        &["branch", "--for", "old", "new"],
        &["tag", "--del", "v1"],
        &["tag", "--for", "v1"],
        &["tag", "v1"],
        &["mv", "--for", "a", "b"],
        &["fetch", "--pru"],
        &["fetch", "--for"],
        &["fetch", "--prune-t"],
        &["fetch", "--multiple", "first"],
        &["fetch", "--verify-signatures", "origin"],
        &["push", "--recurse-submodules=on-demand", "origin", "main"],
        &["symbolic-ref", "--del", "HEAD"],
    ];

    for case in cases {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
}

#[test]
fn safe_commands_are_allowed() {
    let cases: &[&[&str]] = &[
        &["status"],
        &["log"],
        &["diff"],
        &["add", "file"],
        &["commit", "-m", "message"],
        &["clean", "-n"],
        &["clean", "--dry-run"],
        &["stash", "list"],
        &["stash", "show"],
        &["mv", "a", "b"],
        &["branch"],
        &["reflog", "show"],
        &["submodule", "status"],
        &["clean", "--dry"],
        &["clean", "--dry-r"],
        &["clean", "--dr"],
        &["commit", "--mess", "--amend"],
        &["sparse-checkout", "list"],
        &["sparse-checkout", "list", "--cone"],
        &["symbolic-ref", "HEAD"],
        &["symbolic-ref", "--short", "HEAD"],
        &["symbolic-ref", "-q", "HEAD"],
        &["remote", "-v"],
        &["remote", "show", "origin"],
        &["fetch"],
        &["fetch", "--all"],
        &["fetch", "--dry-run"],
        &["fetch", "--no-prune"],
        &["fetch", "--no-force"],
        &["notes", "list"],
        &["notes", "show"],
        &["notes", "get-ref"],
        &["worktree", "list"],
        &["remote", "get-url", "origin"],
        &["submodule", "summary"],
    ];

    for case in cases {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn config_subcommands_that_write_are_guarded() {
    let guarded: &[&[&str]] = &[
        &["config", "set", "branch.main.remote", "origin"],
        &["config", "unset", "branch.main.remote"],
        &["config", "unset", "--all", "branch.main.merge"],
        &["config", "edit"],
        &["config", "rename-section", "branch.old", "branch.new"],
        &["config", "remove-section", "branch.old"],
        &["config", "--local", "unset", "branch.main.description"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
    let allowed: &[&[&str]] = &[&["config", "list"], &["config", "branch.main.remote"]];
    for case in allowed {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn branch_read_only_inspection_is_allowed() {
    let cases: &[&[&str]] = &[
        &["branch"],
        &["branch", "-a"],
        &["branch", "-r"],
        &["branch", "-v"],
        &["branch", "-vv"],
        &["branch", "-avv"],
        &["branch", "-i", "--list", "FEAT*"],
        &["branch", "--list"],
        &["branch", "--list", "feature/*"],
        &["branch", "-l", "feature/*"],
        &["branch", "--all", "--list", "feature/*"],
        &["branch", "--show-current"],
        &["branch", "--contains", "HEAD"],
        &["branch", "--cont", "HEAD"],
        &["branch", "--no-contains", "HEAD"],
        &["branch", "--merged"],
        &["branch", "--merged", "main"],
        &["branch", "--no-merged", "main"],
        &["branch", "--points-at", "HEAD"],
        &["branch", "--sort=-committerdate"],
        &["branch", "--sort", "-committerdate"],
        &["branch", "--format=%(refname:short)"],
        &["branch", "--omit-empty", "--format=%(refname)"],
        &["branch", "--abbrev=8", "-v"],
        &["branch", "--no-abbrev", "-v"],
        &["branch", "--column"],
        &["branch", "--no-color"],
    ];
    for case in cases {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn branch_mutations_are_guarded() {
    let cases: &[&[&str]] = &[
        // Rename, including the current-branch form and abbreviations.
        &["branch", "-m", "new"],
        &["branch", "-m", "old", "new"],
        &["branch", "-M", "old", "new"],
        &["branch", "-vm", "old", "new"],
        &["branch", "--move", "old", "new"],
        &["branch", "--mov", "old", "new"],
        &["branch", "--force", "--move", "old", "new"],
        // Copy.
        &["branch", "-c", "old", "new"],
        &["branch", "-C", "old", "new"],
        &["branch", "--copy", "old", "new"],
        &["branch", "--cop", "old", "new"],
        // Upstream modification.
        &["branch", "-u", "origin/main"],
        &["branch", "-uorigin/main"],
        &["branch", "-u", "origin/main", "topic"],
        &["branch", "--set-upstream-to=origin/main"],
        &["branch", "--set-upstream-to", "origin/main"],
        &["branch", "--set-upstream-to=origin/main", "topic"],
        &["branch", "--set-upstream-t=origin/main"],
        &["branch", "--set-upstream", "origin/main"],
        // Upstream removal.
        &["branch", "--unset-upstream"],
        &["branch", "--unset-upstream", "topic"],
        &["branch", "--unset-up"],
        &["branch", "--unset"],
        // Description editing.
        &["branch", "--edit-description"],
        &["branch", "--edit-description", "topic"],
        &["branch", "--edit-desc"],
        &["branch", "--edit"],
        // Creation and tracking configuration.
        &["branch", "topic"],
        &["branch", "topic", "HEAD~1"],
        &["branch", "--track", "topic", "origin/main"],
        &["branch", "-t", "topic", "origin/main"],
        &["branch", "--no-track", "topic"],
        &["branch", "--create-reflog", "topic"],
        &["branch", "-f", "topic", "HEAD"],
        &["branch", "--", "topic"],
        &["branch", "--", "--list"],
        // Deletion.
        &["branch", "-d", "topic"],
        &["branch", "-D", "topic"],
        &["branch", "--delete", "topic"],
        // A mutation wins even when list options are present.
        &["branch", "--list", "-m", "old", "new"],
        &["branch", "-a", "--edit-description"],
        &["branch", "-v", "--unset-upstream"],
        &["branch", "--list", "--set-upstream-to=origin/main"],
        &["branch", "--contains", "HEAD", "-D", "topic"],
        // Ambiguous, unknown or future options are never read-only.
        &["branch", "--c"],
        &["branch", "--future-option"],
        &["branch", "-Z"],
        &["branch", "-vZ"],
    ];
    for case in cases {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
}

#[test]
fn git_metadata_mutators_and_unknown_operations_are_guarded() {
    let cases: &[&[&str]] = &[
        &["notes", "add", "-m", "msg", "HEAD"],
        &["notes", "add", "-f", "-m", "replacement", "HEAD"],
        &["notes", "append", "-m", "msg", "HEAD"],
        &["notes", "edit", "HEAD"],
        &["notes", "copy", "HEAD", "HEAD~1"],
        &["notes", "merge", "refs/notes/other"],
        &["remote", "add", "origin", "https://example.invalid/repo"],
        &["remote", "rename", "origin", "upstream"],
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.invalid/repo",
        ],
        &["remote", "set-head", "origin", "main"],
        &["remote", "set-branches", "origin", "main"],
        &[
            "submodule",
            "add",
            "https://example.invalid/repo",
            "vendor/repo",
        ],
        &["submodule", "init"],
        &["submodule", "sync"],
        &["submodule", "set-branch", "--branch", "main", "vendor/repo"],
        &[
            "submodule",
            "set-url",
            "vendor/repo",
            "https://example.invalid/repo",
        ],
        &["remote", "future-operation"],
        &["notes", "future-operation"],
        &["submodule", "future-operation"],
    ];
    for case in cases {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
}

#[test]
fn global_options_before_the_subcommand_are_handled() {
    assert_eq!(
        classify_args(&["-C", "/tmp/repo", "reset", "--hard"]),
        Decision::Guard
    );
    // `-c` is honoured: a setting every command can trigger guards `status`.
    assert_eq!(
        classify_args(&["-c", "core.fsmonitor=/tmp/hook", "status"]),
        Decision::Guard
    );
    // A plain pager that `status` never starts is not a reason to guard it.
    assert_eq!(
        classify_args(&["-c", "core.pager=cat", "status"]),
        Decision::Allow
    );
    assert_eq!(
        classify_args(&["--git-dir=/tmp/repo/.git", "clean", "-fdx"]),
        Decision::Guard
    );
    assert_eq!(
        classify_args(&["--work-tree", "/tmp/work", "checkout", "--", "."]),
        Decision::Guard
    );
    assert_eq!(classify_args(&["--no-pager", "log"]), Decision::Allow);
}

#[test]
fn option_values_are_not_mistaken_for_flags() {
    assert_eq!(classify_args(&["commit", "-m", "--amend"]), Decision::Allow);
    assert_eq!(
        classify_args(&["commit", "--message", "--amend"]),
        Decision::Allow
    );
    assert_eq!(classify_args(&["tag", "-m", "-d", "v1"]), Decision::Guard);
    assert_eq!(classify_args(&["clean", "-e", "-n", "-f"]), Decision::Guard);
    assert_eq!(
        classify_args(&["mv", "-n", "-f", "a", "b"]),
        Decision::Allow
    );
}

#[test]
fn aliases_are_resolved_and_shell_aliases_are_guarded() {
    let mut aliases = HashMap::new();
    aliases.insert(OsString::from("co"), args(&["checkout"]));
    aliases.insert(OsString::from("st"), args(&["status"]));
    aliases.insert(OsString::from("wipe"), args(&["!rm -rf ."]));
    aliases.insert(OsString::from("nested"), args(&["co"]));
    aliases.insert(OsString::from("cleanup"), args(&["clean"]));
    aliases.insert(OsString::from("a"), args(&["b"]));
    aliases.insert(OsString::from("b"), args(&["a"]));

    assert_eq!(
        classify_clean(&args(&["co", "--", "."]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify_clean(&args(&["st"]), &aliases).decision,
        Decision::Allow
    );
    assert_eq!(
        classify_clean(&args(&["wipe"]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify_clean(&args(&["nested"]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify_clean(&args(&["cleanup", "-n"]), &aliases).decision,
        Decision::Allow
    );
    assert_eq!(
        classify_clean(&args(&["a"]), &aliases).decision,
        Decision::Guard
    );
}

#[test]
fn aliases_never_override_builtin_commands() {
    let mut aliases = AliasMap::new();
    aliases.insert(OsString::from("reset"), args(&["status"]));
    aliases.insert(OsString::from("status"), args(&["reset"]));
    aliases.insert(OsString::from("checkout"), args(&["status"]));

    assert_eq!(
        classify_clean(&args(&["reset", "--hard"]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify_clean(&args(&["checkout", "--", "."]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify_clean(&args(&["status"]), &aliases).decision,
        Decision::Allow
    );
}

#[test]
fn alias_names_match_regardless_of_case() {
    let mut aliases = AliasMap::new();
    aliases.insert(OsString::from("co"), args(&["checkout"]));
    aliases.insert(OsString::from("Wipe"), args(&["!rm -rf ."]));

    assert_eq!(
        classify_clean(&args(&["CO", "--", "."]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify_clean(&args(&["wipe"]), &aliases).decision,
        Decision::Guard
    );

    let mut upper_key = AliasMap::new();
    upper_key.insert(OsString::from("CO"), args(&["checkout"]));
    assert_eq!(
        classify_clean(&args(&["co", "--", "."]), &upper_key).decision,
        Decision::Guard
    );
}

#[test]
fn command_line_aliases_are_detected_and_resolved() {
    let cases: &[&[&str]] = &[
        &["-c", "alias.co=checkout", "co", "--", "."],
        &["-c", "alias.Co=checkout", "CO", "--", "."],
        &["-c", "alias.wipe=!rm -rf .", "wipe"],
        &["-c", "alias.co=reset", "CO", "--hard"],
        &[
            "-c",
            "alias.co=checkout",
            "-c",
            "alias.st=status",
            "co",
            "--",
            ".",
        ],
    ];
    for case in cases {
        let args = args(case);
        let aliases = command_line_aliases_with_env(&args, |_| None);
        assert_eq!(
            classify_clean(&args, &aliases).decision,
            Decision::Guard,
            "{case:?}"
        );
    }

    let builtin = args(&["-c", "alias.reset=status", "reset", "--hard"]);
    let aliases = command_line_aliases_with_env(&builtin, |_| None);
    assert_eq!(classify_clean(&builtin, &aliases).decision, Decision::Guard);
}

#[test]
fn worktree_add_orphan_branch_is_not_mistaken_for_destination() {
    let args = args(&[
        "worktree",
        "add",
        "--orphan",
        "new-branch",
        "/tmp/outside-worktree",
    ]);
    assert_eq!(
        worktree_add_target_resolved(&args),
        Some(OsString::from("/tmp/outside-worktree"))
    );
}

#[test]
fn worktree_remove_target_is_extracted_after_alias_resolution() {
    let aliases = AliasMap::new();
    assert_eq!(
        worktree_remove_target(&args(&["worktree", "remove", "--force", "../wt"]), &aliases),
        Some(OsString::from("../wt"))
    );
    let mut aliases = AliasMap::new();
    aliases.insert(
        OsString::from("wt-rm"),
        args(&["worktree", "remove", "--force"]),
    );
    assert_eq!(
        worktree_remove_target(&args(&["wt-rm", "../wt"]), &aliases),
        Some(OsString::from("../wt"))
    );
}

#[test]
fn unknown_and_external_subcommands_are_guarded() {
    assert_eq!(classify_args(&["custom-helper"]), Decision::Guard);
    assert_eq!(classify_args(&["mutate"]), Decision::Guard);
}

#[cfg(unix)]
#[test]
fn non_utf8_subcommands_are_guarded() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let args = vec![OsString::from_vec(vec![b'f', 0xff])];
    assert_eq!(
        classify_clean(&args, &AliasMap::new()).decision,
        Decision::Guard
    );
}

#[test]
fn optional_value_long_options_do_not_consume_next_flag() {
    let guarded: &[&[&str]] = &[
        &["branch", "--abbrev", "--delete", "victim"],
        &["branch", "--color", "--delete", "victim"],
        &["branch", "--column", "--delete", "victim"],
        &["branch", "--abbrev=4", "--delete", "victim"],
        &["branch", "--color=always", "--delete", "victim"],
        &["branch", "--column=always", "--delete", "victim"],
        &["tag", "--color", "--delete", "v1"],
        &["tag", "--column", "--delete", "v1"],
        &["tag", "--color=always", "--delete", "v1"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
    for case in [
        &["branch", "--abbrev", "--list"][..],
        &["branch", "--color", "--list"][..],
        &["tag", "--color", "--list"][..],
        &["tag", "--contains", "HEAD"][..],
    ] {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn fetch_force_variants_and_config_are_guarded() {
    let guarded: &[&[&str]] = &[
        &["fetch", "--stdin"],
        &["fetch", "--std"],
        &["fetch", "--refmap=+main:backup", "origin", "main"],
        &["fetch", "--refmap=main:backup", "origin", "main"],
        &["fetch", "--refmap", "+main:backup", "origin", "main"],
        &["fetch", "--refm=+main:backup", "origin"],
        &["fetch", "-u"],
        &["fetch", "--update-head-ok"],
        &["fetch", "--update-head"],
        &["fetch", "--auto-gc"],
        &["fetch", "--auto-maintenance"],
        &["-c", "fetch.prune=true", "fetch"],
        &["-c", "fetch.pruneTags=true", "fetch"],
        &["-c", "remote.origin.prune=true", "fetch", "origin"],
        &["-c", "remote.origin.pruneTags=true", "fetch", "origin"],
        &["-c", "remote.origin.mirror=true", "fetch", "origin"],
        &[
            "-c",
            "remote.origin.fetch=+refs/heads/main:refs/heads/backup",
            "fetch",
            "origin",
        ],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
    let allowed: &[&[&str]] = &[
        &["fetch", "--no-prune"],
        &["fetch", "--no-force"],
        &["fetch", "--no-stdin"],
        &["-c", "fetch.prune=false", "fetch"],
        &["-c", "remote.origin.prune=false", "fetch", "origin"],
        &[
            "-c",
            "remote.origin.fetch=refs/heads/main:refs/heads/backup",
            "fetch",
            "origin",
        ],
    ];
    for case in allowed {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn remote_reflog_and_new_builtins_are_guarded() {
    let guarded: &[&[&str]] = &[
        &["remote", "-v", "remove", "origin"],
        &["remote", "-v", "prune", "origin"],
        &["remote", "--verbose", "remove", "origin"],
        &["remote", "update", "--prune"],
        &["remote", "update", "-p"],
        &["reflog", "drop", "--all"],
        &["reflog", "write", "HEAD"],
        &["refs", "migrate", "--ref-format=reftable"],
        &["refs", "optimize"],
        &["replay", "--advance", "main", "HEAD~1..HEAD"],
        &["replay"],
        &["pack-refs", "--all"],
        &["commit-graph", "write"],
        &["rerere"],
        &["worktree", "move", "../wt", "../wt2"],
        &["worktree", "prune"],
        &["worktree", "repair", "../wt"],
        &["submodule", "absorbgitdirs"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
    let allowed: &[&[&str]] = &[
        &["remote", "-v"],
        &["remote", "update"],
        &["reflog", "show"],
        &["reflog", "list"],
        &["reflog", "HEAD"],
        &["reflog"],
    ];
    for case in allowed {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn safe_read_only_and_output_commands_are_classified() {
    let allowed: &[&[&str]] = &[
        &["whatchanged"],
        &["rev-parse", "HEAD"],
        &["ls-files"],
        &["show", "--stat"],
        &["blame", "file"],
        &["grep", "needle"],
        &["config", "--get", "user.name"],
        &["config", "--list"],
        &["config", "--global", "user.name"],
        &["config", "user.name"],
        &["clone", "url"],
        &["archive", "HEAD"],
        &["bundle", "verify", "x.bundle"],
        &["format-patch", "--stdout", "-1"],
    ];
    for case in allowed {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
    let guarded: &[&[&str]] = &[
        &["archive", "-o", "out.tar", "HEAD"],
        &["push", "origin", "main"],
        &["init"],
        &["archive", "--output=out.tar", "HEAD"],
        &["diff", "--output=out.diff"],
        &["log", "--output=out.log"],
        &["show", "--output=out.txt"],
        &["bundle", "create", "out.bundle", "HEAD"],
        &["format-patch", "-1"],
        &["config", "user.name", "value"],
        &["config", "--global", "--edit"],
        &["config", "--system", "--unset", "user.name"],
        &["config", "--unset", "user.name"],
        &["config", "--add", "core.foo", "bar"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
}

#[test]
fn output_file_options_are_guarded_across_all_read_commands() {
    let guarded: &[&[&str]] = &[
        &["diff-tree", "--output=out.txt", "HEAD"],
        &["diff-files", "--output=out.txt"],
        &["diff-index", "--output=out.txt", "HEAD"],
        &["whatchanged", "--output=out.txt"],
        &[
            "range-diff",
            "--output=out.txt",
            "HEAD~2..HEAD",
            "HEAD~2..HEAD",
        ],
        &["shortlog", "--output=out.txt", "HEAD"],
        &["blame", "--output=out.txt", "file"],
        &["annotate", "--output=out.txt", "file"],
        &["rev-list", "--output=out.txt", "HEAD"],
        &["reflog", "show", "--output=out.txt"],
        &["stash", "list", "--output=out.txt"],
        &["stash", "show", "--output=out.txt"],
        &["diff", "--output=out.txt"],
        &["log", "--output=out.txt"],
        &["show", "--output=out.txt"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
}

#[test]
fn negated_dry_run_and_stdout_options_cannot_be_treated_as_safe() {
    let guarded: &[&[&str]] = &[
        &["clean", "-n", "--no-dry-run", "-f"],
        &["clean", "--dry-run", "--no-dry-run", "-f"],
        &["clean", "--no-dry", "-n", "-f"],
        &["mv", "-n", "--no-dry-run", "-f", "a", "b"],
        &["mv", "--dry-run", "--no-dry-run", "-f", "a", "b"],
        &["format-patch", "--stdout", "--no-stdout", "-1"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }

    let allowed: &[&[&str]] = &[
        &["clean", "-n", "-f"],
        &["clean", "--dry-run"],
        &["mv", "-n", "-f", "a", "b"],
        &["format-patch", "--stdout", "-1"],
    ];
    for case in allowed {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn stash_pathspecs_after_separator_are_not_subcommands() {
    for case in [
        &["stash", "--", "list"][..],
        &["stash", "--", "show"][..],
        &["stash", "--", "list", "show"][..],
    ] {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
    assert_eq!(classify_args(&["stash", "list"]), Decision::Allow);
    assert_eq!(classify_args(&["stash", "show"]), Decision::Allow);
    assert_eq!(
        classify_args(&["stash", "list", "--", "file"]),
        Decision::Allow
    );
}

#[test]
fn custom_git_exec_path_is_guarded() {
    assert_eq!(
        classify_args(&["--exec-path=/tmp/untrusted-git", "status"]),
        Decision::Guard
    );
}

#[test]
fn external_program_options_are_guarded_even_on_read_only_commands() {
    let guarded: &[&[&str]] = &[
        &["grep", "-O", "pager-command", "needle"],
        &["grep", "-Opager-command", "needle"],
        &["grep", "--open-files-in-pager=pager-command", "needle"],
        &["ls-remote", "--upload-pack=upload-command", "origin"],
        &["ls-remote", "--upload-pack", "upload-command", "origin"],
        &["fetch", "--upload-pack=upload-command", "origin"],
        &["push", "--receive-pack=receive-command", "origin", "main"],
        &["push", "--exec=receive-command", "origin", "main"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
}

#[test]
fn clone_options_that_run_programs_or_redirect_metadata_are_guarded() {
    let guarded: &[&[&str]] = &[
        &["clone", "--upload-pack=upload-command", "url"],
        &["clone", "--upload-pack", "upload-command", "url"],
        &["clone", "-u", "upload-command", "url"],
        &["clone", "--template=/tmp/hooks", "url"],
        &["clone", "--template", "/tmp/hooks", "url"],
        &["clone", "--config", "core.fsmonitor=/tmp/hook", "url"],
        &["clone", "-c", "core.fsmonitor=/tmp/hook", "url"],
        &["clone", "-ccore.fsmonitor=/tmp/hook", "url"],
        &["clone", "--recurse-submodules", "url"],
        &["clone", "--recursive", "url"],
        &["clone", "--separate-git-dir=/tmp/elsewhere", "url"],
        &["clone", "--separate-git-dir", "/tmp/elsewhere", "url"],
        &["clone", "ext::sh -c touch% /tmp/x", "copy"],
        &["clone", "fd::17", "copy"],
        &["clone", "--bare", "ext::sh -c true", "copy"],
        &["clone", "-uupload-command", "url"],
        &["clone", "--template", "/tmp/template", "origin"],
        &["clone", "--config", "core.hooksPath=/tmp/hooks", "origin"],
        &["clone", "helper::repo", "dest"],
        &["clone", "--bundle-uri=/tmp/bundle", "url"],
        &[
            "clone",
            "--also-filter-submodules",
            "--filter=blob:none",
            "url",
        ],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
    let allowed: &[&[&str]] = &[
        &["clone", "url"],
        &["clone", "url", "copy"],
        &["clone", "--bare", "url", "copy.git"],
        &["clone", "--depth", "1", "url"],
        &["clone", "-b", "main", "--single-branch", "url"],
        &["clone", "--origin", "upstream", "url"],
        &["clone", "https://example.com/repo.git", "copy"],
        &["clone", "--no-template", "url"],
        &["clone", "--depth", "1", "url", "dir"],
        &["clone", "-b", "main", "url", "dir"],
        &["clone", "--object-format", "sha256", "url"],
    ];
    for case in allowed {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn command_line_config_that_enables_external_hooks_is_guarded() {
    let guarded: &[&[&str]] = &[
        &["-c", "core.fsmonitor=/tmp/flash-hook", "status"],
        &["-c", "diff.external=/tmp/flash-diff", "status"],
        &["-c", "diff.custom.command=/tmp/flash-driver", "status"],
        &["-c", "diff.custom.textconv=/tmp/flash-converter", "status"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }

    let allowed: &[&[&str]] = &[
        &["-c", "core.fsmonitor=true", "status"],
        &["-c", "core.fsmonitor=false", "status"],
        &["-c", "diff.external=", "status"],
    ];
    for case in allowed {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn init_metadata_redirection_and_push_upstream_writes_are_guarded() {
    let guarded: &[&[&str]] = &[
        &["init", "--bare"],
        &["--bare", "init"],
        &["-C", ".", "--bare", "init"],
        &["--git-dir=/tmp/redirected.git", "init"],
        &["--git-dir", "/tmp/redirected.git", "init"],
        &[
            "--git-dir=/tmp/redirected.git",
            "--work-tree=/tmp/worktree",
            "init",
        ],
        &["init", "--separate-git-dir=../git-metadata"],
        &["init", "--shared=group"],
        &["init", "--template=/tmp/template"],
        &["init-db"],
        &["push", "-u", "origin", "main"],
        &["push", "--set-upstream", "origin", "main"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
    // The pure classifier cannot know whether this is a nested init; runtime
    // execution permits it only after proving there is no containing repo.
    assert_eq!(classify_args(&["init"]), Decision::Guard);
}

#[test]
fn alias_quoting_backslashes_newlines_and_parse_errors() {
    let cases: &[&[&str]] = &[
        &["-c", "alias.x=branch \"--delete\" victim", "x"],
        &["-c", "alias.f=fetch --for\"ce\"", "f"],
        &["-c", "alias.f=fetch --for\\ce", "f"],
        &["-c", "alias.f=fetch origin \"+main:backup\"", "f"],
        &["-c", "alias.x=branch\n--delete\nvictim", "x"],
        &["-c", "alias.x=branch \"--delete", "x"],
        &["-c", "alias.x=status --short\\", "x"],
    ];
    for case in cases {
        let args = args(case);
        let aliases = command_line_aliases_with_env(&args, |_| None);
        assert_eq!(
            classify_clean(&args, &aliases).decision,
            Decision::Guard,
            "{case:?}"
        );
    }
}

#[test]
fn config_env_alias_overrides_are_resolved() {
    let args = args(&[
        "-c",
        "alias.wipe=status",
        "--config-env=alias.wipe=WIPE",
        "wipe",
    ]);
    let config = GitConfig::from_args_and_env_with(&args, |name| {
        (name == "WIPE").then(|| OsString::from("reset --hard"))
    })
    .expect("config");
    let aliases = config.aliases();
    assert_eq!(
        classify_with(&args, &aliases, &config, &CommandSet::static_set()).decision,
        Decision::Guard
    );
}

#[test]
fn env_config_aliases_are_resolved() {
    let args = args(&["co", "--", "."]);
    let aliases = command_line_aliases_with_env(&args, |name| match name {
        "GIT_CONFIG_COUNT" => Some(OsString::from("1")),
        "GIT_CONFIG_KEY_0" => Some(OsString::from("alias.co")),
        "GIT_CONFIG_VALUE_0" => Some(OsString::from("checkout")),
        _ => None,
    });
    assert_eq!(classify_clean(&args, &aliases).decision, Decision::Guard);

    let aliases = command_line_aliases_with_env(&args, |name| {
        (name == "GIT_CONFIG_PARAMETERS").then(|| OsString::from("'alias.co=checkout'"))
    });
    assert_eq!(classify_clean(&args, &aliases).decision, Decision::Guard);
}

#[test]
fn deprecated_whatchanged_alias_is_resolved() {
    assert_eq!(classify_args(&["whatchanged"]), Decision::Allow);
    let mut aliases = AliasMap::new();
    aliases.insert(OsString::from("whatchanged"), args(&["reset", "--hard"]));
    assert_eq!(
        classify_clean(&args(&["whatchanged", "--hard"]), &aliases).decision,
        Decision::Guard
    );
    let args = args(&["-c", "alias.whatchanged=checkout", "whatchanged", "--", "."]);
    let aliases = command_line_aliases_with_env(&args, |_| None);
    assert_eq!(classify_clean(&args, &aliases).decision, Decision::Guard);
}

#[test]
fn alias_expansion_globals_are_resolved() {
    let mut aliases = AliasMap::new();
    aliases.insert(
        OsString::from("evil"),
        args(&["-C", "/tmp/other", "reset", "--hard"]),
    );
    let resolution = resolve_invocation(&args(&["evil"]), &aliases, &CommandSet::static_set());
    let Resolution::Resolved(resolved) = resolution else {
        panic!("expected resolved invocation");
    };
    assert_eq!(resolved[0], OsString::from("-C"));
    assert_eq!(resolved[1], OsString::from("/tmp/other"));
    assert_eq!(
        classify_clean(&args(&["evil"]), &aliases).decision,
        Decision::Guard
    );

    for expansion in [
        &[
            "--git-dir=/tmp/other/.git",
            "--work-tree=/tmp/other",
            "reset",
            "--hard",
        ][..],
        &["-c", "core.worktree=/tmp/other", "reset", "--hard"][..],
    ] {
        let mut aliases = AliasMap::new();
        aliases.insert(OsString::from("evil"), args(expansion));
        assert_eq!(
            classify_clean(&args(&["evil"]), &aliases).decision,
            Decision::Guard
        );
    }

    let mut aliases = AliasMap::new();
    aliases.insert(
        OsString::from("wt-rm"),
        args(&["-C", "/tmp/other", "worktree", "remove", "--force"]),
    );
    assert_eq!(
        worktree_remove_target(&args(&["wt-rm", "../wt"]), &aliases),
        Some(OsString::from("../wt"))
    );
}

#[test]
fn unresolved_aliases_are_reported() {
    let mut aliases = AliasMap::new();
    aliases.insert(OsString::from("wipe"), args(&["!rm -rf ."]));
    assert_eq!(
        resolve_invocation(&args(&["wipe"]), &aliases, &CommandSet::static_set()),
        Resolution::ShellAlias
    );

    let mut aliases = AliasMap::new();
    aliases.insert(OsString::from("a"), args(&["b"]));
    aliases.insert(OsString::from("b"), args(&["a"]));
    assert_eq!(
        resolve_invocation(&args(&["a"]), &aliases, &CommandSet::static_set()),
        Resolution::AliasLimit
    );

    let mut aliases = AliasMap::new();
    aliases.insert(OsString::from("reset"), args(&["status"]));
    assert_eq!(
        resolve_invocation(
            &args(&["reset", "--hard"]),
            &aliases,
            &CommandSet::static_set()
        ),
        Resolution::Resolved(args(&["reset", "--hard"]))
    );
}

#[test]
fn effective_working_dir_applies_dash_c_in_order() {
    let cwd = std::env::current_dir().expect("cwd");
    let canonical = std::fs::canonicalize(cwd).expect("canonical cwd");
    assert_eq!(
        effective_working_dir(&args(&["-C", "."])).expect("resolve"),
        canonical
    );
    assert_eq!(
        effective_working_dir(&args(&["-c", "-C", "-C", "."])).expect("resolve"),
        canonical
    );
}

#[test]
fn worktree_add_that_resets_a_branch_is_guarded() {
    let guarded: &[&[&str]] = &[
        &["worktree", "add", "../wt"],
        &["worktree", "add", "-b", "new", "../wt"],
        &["worktree", "add", "-B", "victim", "../wt"],
        &["worktree", "add", "-Bvictim", "../wt"],
        &["worktree", "add", "-fB", "victim", "../wt"],
        &["worktree", "add", "../wt", "-B", "victim"],
        &[
            "worktree", "add", "--force", "-B", "victim", "../wt", "main",
        ],
        &["worktree", "add", "--force", "--detach", "../wt"],
        &["worktree", "add", "--lock", "--detach", "../wt"],
        &["worktree", "add", "--track", "--detach", "../wt"],
        &["worktree", "add", "--no-track", "--detach", "../wt"],
        &["worktree", "add", "--orphan", "--detach", "../wt"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
    let allowed: &[&[&str]] = &[&["worktree", "list"]];
    for case in allowed {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn push_into_this_repository_is_guarded_but_pushing_elsewhere_is_not() {
    let repo = tempfile::tempdir().expect("repo dir");
    std::fs::create_dir(repo.path().join(".git")).expect("fake .git");
    std::fs::create_dir(repo.path().join("src")).expect("subdir");
    let other = tempfile::tempdir().expect("other dir");
    let repo_path = repo.path().to_str().expect("utf-8 path");
    let src_path = repo.path().join("src");
    let src_path = src_path.to_str().expect("utf-8 path");
    let other_path = other.path().to_str().expect("utf-8 path");
    let git_dir = repo.path().join(".git");
    let git_dir = git_dir.to_str().expect("utf-8 path");
    let self_remote = format!("remote.self.url={repo_path}");
    let self_pushurl = format!("remote.out.pushurl={repo_path}");
    let elsewhere = format!("remote.other.url={other_path}");

    let guarded: Vec<Vec<&str>> = vec![
        vec!["-C", repo_path, "push", ".", ":victim"],
        vec!["-C", repo_path, "push"],
        vec!["-C", repo_path, "push", "--delete", ".", "victim"],
        vec!["-C", repo_path, "push", "-f", ".", "feature:victim"],
        vec!["-C", repo_path, "push", ".", "+feature:refs/heads/victim"],
        vec!["-C", repo_path, "push", ".", ":refs/tags/v1"],
        vec!["-C", repo_path, "push", repo_path, ":victim"],
        vec!["-C", repo_path, "push", git_dir, ":victim"],
        vec!["-C", repo_path, "push", "--repo=.", ":victim"],
        vec!["-C", src_path, "push", ".", ":victim"],
        vec!["-C", src_path, "push", "..", ":victim"],
        vec![
            "-c",
            &self_remote,
            "-C",
            repo_path,
            "push",
            "self",
            ":victim",
        ],
        vec![
            "-c",
            &self_pushurl,
            "-C",
            repo_path,
            "push",
            "out",
            ":victim",
        ],
    ];
    for case in &guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }

    let allowed: Vec<Vec<&str>> = vec![
        vec![
            "-c",
            "remote.origin.url=https://example.invalid/repo.git",
            "-C",
            repo_path,
            "push",
            "origin",
            "main",
        ],
        vec![
            "-c",
            "remote.origin.url=https://example.invalid/repo.git",
            "-C",
            repo_path,
            "push",
            "-f",
            "origin",
            "main",
        ],
        vec![
            "-c",
            "remote.origin.url=https://example.invalid/repo.git",
            "-C",
            repo_path,
            "push",
            "--delete",
            "origin",
            "feature",
        ],
        vec!["-C", repo_path, "push", other_path, ":victim"],
        vec![
            "-C",
            repo_path,
            "push",
            "git@example.invalid:me/repo.git",
            "main",
        ],
        vec![
            "-C",
            repo_path,
            "push",
            "https://example.invalid/repo.git",
            "main",
        ],
        vec![
            "-C",
            repo_path,
            "push",
            "ssh://example.invalid/repo.git",
            "main",
        ],
        vec![
            "-c", &elsewhere, "-C", repo_path, "push", "other", ":victim",
        ],
    ];
    for case in &allowed {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

/// Classify with an injected process environment, so the result never depends
/// on the variables of whoever runs the tests.
fn classify_in_env(values: &[&str], vars: &[(&str, &str)]) -> Decision {
    let arguments = args(values);
    let config = GitConfig::from_args_and_env_with(&arguments, |name| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(*value))
    })
    .expect("config");
    classify_with(
        &arguments,
        &AliasMap::new(),
        &config,
        &CommandSet::static_set(),
    )
    .decision
}

#[test]
fn ordinary_editors_and_pagers_in_the_environment_do_not_guard_safe_commands() {
    let cases: &[&[(&str, &str)]] = &[
        &[("EDITOR", "vim")],
        &[("EDITOR", "/usr/bin/vim")],
        &[("VISUAL", "code --wait")],
        &[("GIT_EDITOR", "true")],
        &[("GIT_EDITOR", ":")],
        &[("GIT_SEQUENCE_EDITOR", ":")],
        &[("PAGER", "less")],
        &[("GIT_PAGER", "less -FRX")],
        &[("GIT_PAGER", "cat")],
        &[("MANPAGER", "less")],
        &[("LESSOPEN", "| /usr/bin/lesspipe %s")],
        &[("LESSCLOSE", "/usr/bin/lesspipe %s %s")],
        &[
            ("EDITOR", "nvim"),
            ("PAGER", "less"),
            ("GIT_EDITOR", "true"),
        ],
        &[("EDITOR", ""), ("PAGER", "")],
    ];
    for vars in cases {
        for command in [
            &["status", "--short"][..],
            &["log", "--oneline"][..],
            &["diff"][..],
        ] {
            assert_eq!(classify_in_env(command, vars), Decision::Allow, "{vars:?}");
        }
    }
}

#[test]
fn guarded_commands_stay_guarded_with_an_editor_or_pager_set() {
    let vars = [("EDITOR", "vim"), ("PAGER", "less")];
    for command in [
        &["reset", "--hard"][..],
        &["clean", "-fdx"][..],
        &["checkout", "--", "."][..],
    ] {
        assert_eq!(
            classify_in_env(command, &vars),
            Decision::Guard,
            "{command:?}"
        );
    }
}

/// Values that are not a plain editor or pager.
const ODD_EDITORS: &[(&str, &str)] = &[
    ("EDITOR", "vim -c !rm"),
    ("EDITOR", "vim -cq"),
    ("EDITOR", "vim +!rm"),
    ("EDITOR", "vim -S evil.vim"),
    ("EDITOR", "env X=1 vim"),
    ("EDITOR", "/home/someone/bin/vim"),
    ("EDITOR", "/tmp/not-an-editor"),
    ("VISUAL", "sh"),
    ("GIT_EDITOR", "./editor"),
    ("GIT_EDITOR", "true && evil"),
];

const ODD_PAGERS: &[(&str, &str)] = &[
    ("PAGER", "sh -c 'rm -rf .'"),
    ("PAGER", "sh"),
    ("PAGER", "less; rm -rf ."),
    ("PAGER", "less | tee out"),
    ("PAGER", "less $(evil)"),
    ("PAGER", "`evil`"),
    ("PAGER", "less\nrm"),
    ("PAGER", "/tmp/less"),
    ("PAGER", "../less"),
    ("PAGER", "evil-pager"),
    ("GIT_PAGER", "less --other"),
    ("GIT_PAGER", "less +!rm"),
    ("LESSOPEN", "| /tmp/evil %s"),
    ("LESSOPEN", "| /usr/bin/lesspipe %s; rm x"),
    ("LESSCLOSE", "/tmp/evil %s %s"),
];

#[test]
fn an_editor_that_runs_other_programs_guards_a_command_that_can_open_it() {
    for (name, value) in ODD_EDITORS {
        // `add -e` opens the editor, so the editor is what it would run.
        assert_eq!(
            classify_in_env(&["add", "-e"], &[(name, value)]),
            Decision::Guard,
            "{name}={value:?}"
        );
    }
}

#[test]
fn a_pager_that_runs_other_programs_guards_a_command_that_can_page() {
    for (name, value) in ODD_PAGERS {
        for command in [&["log"][..], &["diff"][..], &["show"][..]] {
            assert_eq!(
                classify_in_env(command, &[(name, value)]),
                Decision::Guard,
                "{command:?} {name}={value:?}"
            );
        }
    }
}

/// `git status` opens no editor and no pager, so an unusual `EDITOR` or `PAGER`
/// does not need a checkpoint before it.
#[test]
fn an_unusual_editor_or_pager_does_not_guard_a_command_that_cannot_start_it() {
    for (name, value) in ODD_EDITORS.iter().chain(ODD_PAGERS) {
        for command in [
            &["status"][..],
            &["rev-parse", "HEAD"][..],
            &["ls-files"][..],
        ] {
            assert_eq!(
                classify_in_env(command, &[(name, value)]),
                Decision::Allow,
                "{command:?} {name}={value:?}"
            );
        }
    }
    // An editor cannot be started by a reader either.
    for (name, value) in ODD_EDITORS {
        assert_eq!(
            classify_in_env(&["log"], &[(name, value)]),
            Decision::Allow,
            "log {name}={value:?}"
        );
    }
}

#[test]
fn diff_and_exec_variables_guard_every_command() {
    for name in ["GIT_EXTERNAL_DIFF", "GIT_EXEC_PATH"] {
        for command in [&["status"][..], &["log"][..], &["rev-parse", "HEAD"][..]] {
            assert_eq!(
                classify_in_env(command, &[(name, "true")]),
                Decision::Guard,
                "{command:?} {name}"
            );
        }
    }
}

const TRANSPORT_VARIABLES: &[&str] = &[
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_PROXY_COMMAND",
];

#[test]
fn transport_variables_guard_a_command_that_can_reach_a_remote() {
    for name in TRANSPORT_VARIABLES {
        for command in [&["clone", "origin", "copy"][..], &["remote", "update"][..]] {
            assert_eq!(
                classify_in_env(command, &[(name, "/home/me/askpass.sh")]),
                Decision::Guard,
                "{command:?} {name}"
            );
        }
    }
}

/// VS Code sets `GIT_ASKPASS` in every integrated terminal. A command that
/// never asks for a password has no reason to checkpoint because of it.
#[test]
fn transport_variables_do_not_guard_a_command_that_cannot_reach_a_remote() {
    for name in TRANSPORT_VARIABLES {
        for command in [
            &["status", "--short"][..],
            &["log", "--oneline"][..],
            &["diff"][..],
            &["show", "HEAD"][..],
            &["rev-parse", "HEAD"][..],
            &["ls-files"][..],
            &["blame", "file.txt"][..],
            &["branch", "--list"][..],
            &["add", "file.txt"][..],
        ] {
            assert_eq!(
                classify_in_env(command, &[(name, "/home/me/askpass.sh")]),
                Decision::Allow,
                "{command:?} {name}"
            );
        }
    }
}

#[test]
fn the_manual_viewer_variable_guards_only_a_command_that_can_show_a_manual() {
    let vars = [("GIT_MAN_VIEWER", "/home/me/viewer")];
    assert_eq!(classify_in_env(&["help", "status"], &vars), Decision::Guard);
    assert_eq!(classify_in_env(&["log", "--help"], &vars), Decision::Guard);
    assert_eq!(classify_in_env(&["status"], &vars), Decision::Allow);
}

/// What a developer's `~/.gitconfig` and shell usually contain.
#[test]
fn a_typical_developer_environment_does_not_guard_read_only_commands() {
    let vars = [
        ("EDITOR", "vim"),
        ("VISUAL", "code --wait"),
        ("PAGER", "less"),
        ("GIT_PAGER", "less -FRX"),
        ("GIT_ASKPASS", "/home/me/.vscode-server/askpass.sh"),
        ("SSH_ASKPASS", "/usr/lib/ssh/ssh-askpass"),
    ];
    for command in [
        &["status", "--short"][..],
        &["log", "--oneline"][..],
        &["diff"][..],
        &["show"][..],
        &["rev-parse", "--show-toplevel"][..],
        &["ls-files"][..],
        &["blame", "file.txt"][..],
        &["branch", "--list"][..],
    ] {
        assert_eq!(
            classify_in_env(command, &vars),
            Decision::Allow,
            "{command:?}"
        );
    }
}

/// `core.editor` and `credential.helper` from a global config, as `-c` settings.
#[test]
fn global_editor_and_credential_settings_do_not_guard_read_only_commands() {
    let settings: &[&[&str]] = &[
        &["-c", "core.editor=nvim"],
        &["-c", "core.editor=code --wait"],
        &["-c", "core.editor=/home/me/bin/my-editor"],
        &["-c", "credential.helper=store"],
        &["-c", "credential.helper=cache --timeout=3600"],
        &["-c", "credential.helper=!gh auth git-credential"],
        &[
            "-c",
            "credential.https://github.com.helper=/home/me/bin/helper",
        ],
        &["-c", "sequence.editor=/home/me/bin/todo"],
        &["-c", "core.askpass=/home/me/askpass"],
        &["-c", "core.sshCommand=ssh -i /home/me/key"],
    ];
    for setting in settings {
        for command in [&["status"][..], &["log"][..], &["diff"][..], &["show"][..]] {
            let mut full: Vec<&str> = setting.to_vec();
            full.extend_from_slice(command);
            assert_eq!(classify_args(&full), Decision::Allow, "{full:?}");
        }
    }
}

#[test]
fn credential_and_transport_settings_guard_a_command_that_can_reach_a_remote() {
    let settings: &[&[&str]] = &[
        &["-c", "credential.helper=!gh auth git-credential"],
        &["-c", "credential.helper=/home/me/bin/helper"],
        &[
            "-c",
            "credential.https://github.com.helper=/home/me/bin/helper",
        ],
        &["-c", "core.askpass=/home/me/askpass"],
        &["-c", "core.sshCommand=ssh -i /home/me/key"],
        &["-c", "core.gitProxy=/home/me/proxy"],
    ];
    for setting in settings {
        let mut full: Vec<&str> = setting.to_vec();
        full.extend_from_slice(&["remote", "update"]);
        assert_eq!(classify_args(&full), Decision::Guard, "{full:?}");
    }
}

#[test]
fn an_unusual_editor_setting_guards_a_command_that_can_open_it() {
    assert_eq!(
        classify_args(&["-c", "core.editor=/home/me/bin/my-editor", "add", "-e"]),
        Decision::Guard
    );
    assert_eq!(
        classify_args(&["-c", "core.editor=nvim", "add", "-e"]),
        Decision::Allow
    );
}

#[test]
fn a_partial_clone_keeps_the_remote_settings_in_force_for_every_command() {
    assert_eq!(
        classify_args(&[
            "-c",
            "extensions.partialclone=origin",
            "-c",
            "core.askpass=/home/me/askpass",
            "status",
        ]),
        Decision::Guard
    );
}

/// `less` runs a `+cmd` or `!cmd` it finds in `LESS` as readily as one on its
/// command line, so the variable must not be a way round the pager rule.
#[test]
fn less_options_that_run_commands_guard_a_command_that_can_page() {
    for value in ["+!touch x", "-FRX +!touch x", "-k/tmp/keys", "-o /tmp/log"] {
        for command in [&["log"][..], &["diff"][..], &["show"][..]] {
            assert_eq!(
                classify_in_env(command, &[("PAGER", "less"), ("LESS", value)]),
                Decision::Guard,
                "{command:?} LESS={value:?}"
            );
        }
        // A command that cannot page is not affected.
        assert_eq!(
            classify_in_env(&["status"], &[("PAGER", "less"), ("LESS", value)]),
            Decision::Allow,
            "status LESS={value:?}"
        );
    }
    assert_eq!(
        classify_in_env(&["log"], &[("BAT_PAGER", "sh -c x")]),
        Decision::Guard
    );
}

#[test]
fn usual_less_options_do_not_guard_safe_commands() {
    for value in ["FRX", "-R", "-FRX", "-iR", "-x4"] {
        for command in [&["status"][..], &["log", "--oneline"][..], &["diff"][..]] {
            assert_eq!(
                classify_in_env(command, &[("PAGER", "less"), ("LESS", value)]),
                Decision::Allow,
                "{command:?} LESS={value:?}"
            );
        }
    }
}
