#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::ffi::OsString;

use flash_cli::guard::classify::{
    AliasMap, CommandSet, Decision, GitConfig, Resolution, classify, classify_with,
    command_line_aliases, command_line_aliases_with_env, effective_working_dir, resolve_invocation,
    worktree_remove_target,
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
        &["fetch", "--refmap=main:backup", "origin", "main"],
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
        &["config", "user.name"],
        &["push", "origin", "main"],
        &["init"],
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
        &["archive", "--output=out.tar", "HEAD"],
        &["diff", "--output=out.diff"],
        &["log", "--output=out.log"],
        &["show", "--output=out.txt"],
        &["bundle", "create", "out.bundle", "HEAD"],
        &["format-patch", "-1"],
        &["config", "user.name", "value"],
        &["config", "--unset", "user.name"],
        &["config", "--add", "core.foo", "bar"],
    ];
    for case in guarded {
        assert_eq!(classify_args(case), Decision::Guard, "{case:?}");
    }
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
        let aliases = command_line_aliases(&args);
        assert_eq!(
            classify(&args, &aliases).decision,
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
    assert_eq!(classify(&args, &aliases).decision, Decision::Guard);

    let aliases = command_line_aliases_with_env(&args, |name| {
        (name == "GIT_CONFIG_PARAMETERS").then(|| OsString::from("'alias.co=checkout'"))
    });
    assert_eq!(classify(&args, &aliases).decision, Decision::Guard);
}

#[test]
fn deprecated_whatchanged_alias_is_resolved() {
    assert_eq!(classify_args(&["whatchanged"]), Decision::Allow);
    let mut aliases = AliasMap::new();
    aliases.insert(OsString::from("whatchanged"), args(&["reset", "--hard"]));
    assert_eq!(
        classify(&args(&["whatchanged", "--hard"]), &aliases).decision,
        Decision::Guard
    );
    let args = args(&["-c", "alias.whatchanged=checkout", "whatchanged", "--", "."]);
    let aliases = command_line_aliases(&args);
    assert_eq!(classify(&args, &aliases).decision, Decision::Guard);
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
        classify(&args(&["evil"]), &aliases).decision,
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
            classify(&args(&["evil"]), &aliases).decision,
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
