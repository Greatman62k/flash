#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::ffi::OsString;

use flash_cli::guard::classify::{
    AliasMap, Decision, classify, command_line_aliases, worktree_remove_target,
};

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

fn classify_args(values: &[&str]) -> Decision {
    classify(&args(values), &AliasMap::new()).decision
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
        &["branch", "--del", "old"],
        &["branch", "--for", "old", "new"],
        &["tag", "--del", "v1"],
        &["tag", "--for", "v1"],
        &["mv", "--for", "a", "b"],
        &["fetch", "--pru"],
        &["fetch", "--for"],
        &["fetch", "--prune-t"],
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
        &["branch", "-m", "old"],
        &["tag", "v1"],
        &["reflog", "show"],
        &["worktree", "add", "../wt"],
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
        &["remote", "add", "origin", "url"],
        &["remote", "rename", "old", "new"],
        &["fetch"],
        &["fetch", "origin", "main"],
        &["fetch", "--all"],
        &["fetch", "--dry-run"],
        &["fetch", "--no-prune"],
        &["fetch", "--no-force"],
        &["fetch", "origin", "main:backup"],
        &["notes", "list"],
        &["notes", "show"],
        &["notes", "add", "-m", "msg"],
        &["worktree", "list"],
    ];

    for case in cases {
        assert_eq!(classify_args(case), Decision::Allow, "{case:?}");
    }
}

#[test]
fn global_options_before_the_subcommand_are_handled() {
    assert_eq!(
        classify_args(&["-C", "/tmp/repo", "reset", "--hard"]),
        Decision::Guard
    );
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
    assert_eq!(classify_args(&["tag", "-m", "-d", "v1"]), Decision::Allow);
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
        classify(&args(&["co", "--", "."]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(classify(&args(&["st"]), &aliases).decision, Decision::Allow);
    assert_eq!(
        classify(&args(&["wipe"]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify(&args(&["nested"]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify(&args(&["cleanup", "-n"]), &aliases).decision,
        Decision::Allow
    );
    assert_eq!(classify(&args(&["a"]), &aliases).decision, Decision::Guard);
}

#[test]
fn aliases_never_override_builtin_commands() {
    let mut aliases = AliasMap::new();
    aliases.insert(OsString::from("reset"), args(&["status"]));
    aliases.insert(OsString::from("status"), args(&["reset"]));
    aliases.insert(OsString::from("checkout"), args(&["status"]));

    assert_eq!(
        classify(&args(&["reset", "--hard"]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify(&args(&["checkout", "--", "."]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify(&args(&["status"]), &aliases).decision,
        Decision::Allow
    );
}

#[test]
fn alias_names_match_regardless_of_case() {
    let mut aliases = AliasMap::new();
    aliases.insert(OsString::from("co"), args(&["checkout"]));
    aliases.insert(OsString::from("Wipe"), args(&["!rm -rf ."]));

    assert_eq!(
        classify(&args(&["CO", "--", "."]), &aliases).decision,
        Decision::Guard
    );
    assert_eq!(
        classify(&args(&["wipe"]), &aliases).decision,
        Decision::Guard
    );

    let mut upper_key = AliasMap::new();
    upper_key.insert(OsString::from("CO"), args(&["checkout"]));
    assert_eq!(
        classify(&args(&["co", "--", "."]), &upper_key).decision,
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
        let aliases = command_line_aliases(&args);
        assert_eq!(
            classify(&args, &aliases).decision,
            Decision::Guard,
            "{case:?}"
        );
    }

    let builtin = args(&["-c", "alias.reset=status", "reset", "--hard"]);
    let aliases = command_line_aliases(&builtin);
    assert_eq!(classify(&builtin, &aliases).decision, Decision::Guard);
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
    assert_eq!(classify(&args, &AliasMap::new()).decision, Decision::Guard);
}
