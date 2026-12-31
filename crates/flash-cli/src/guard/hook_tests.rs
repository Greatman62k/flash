use std::path::Path;

use tempfile::tempdir;

use super::git_invocations;

fn args(command: &str) -> Vec<Vec<String>> {
    git_invocations(command, Path::new("/work"))
        .into_iter()
        .map(|invocation| {
            invocation
                .args
                .into_iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        })
        .collect()
}

#[test]
fn finds_plain_and_absolute_git() {
    assert_eq!(
        args("/usr/bin/git reset --hard"),
        vec![vec!["reset", "--hard"]]
    );
    assert_eq!(args("git status --short"), vec![vec!["status", "--short"]]);
}

#[test]
fn ignores_git_text_in_quotes() {
    assert!(args("echo \"git reset --hard\"").is_empty());
    assert!(args("printf 'git reset --hard'").is_empty());
}

#[test]
fn finds_git_in_command_substitutions() {
    assert_eq!(
        args("echo \"$(/usr/bin/git reset --hard)\""),
        vec![vec!["reset", "--hard"]]
    );
    assert_eq!(args("echo `git clean -fdx`"), vec![vec!["clean", "-fdx"]]);
}

#[test]
fn finds_git_in_chains_and_shells() {
    assert_eq!(
        args("git reset --hard && /usr/bin/git clean -fdx"),
        vec![vec!["reset", "--hard"], vec!["clean", "-fdx"]]
    );
    assert_eq!(
        args("bash -c '/usr/bin/git clean -fdx'"),
        vec![vec!["clean", "-fdx"]]
    );
    assert_eq!(
        args("sh -lc \"bash -c 'git reset --hard'\""),
        vec![vec!["reset", "--hard"]]
    );
    assert_eq!(
        args("if true; then /usr/bin/git reset --hard; fi"),
        vec![vec!["reset", "--hard"]]
    );
}

#[test]
fn finds_git_through_wrappers() {
    assert_eq!(
        args("env PATH=/usr/bin:/bin /usr/bin/git reset --hard"),
        vec![vec!["reset", "--hard"]]
    );
    assert_eq!(
        args("sudo -u root /usr/bin/git reset --hard"),
        vec![vec!["reset", "--hard"]]
    );
    assert_eq!(
        args("FOO=1 xargs -0 git reset --hard"),
        vec![vec!["reset", "--hard"]]
    );
    assert_eq!(
        args("timeout 30 nice -n 5 /usr/bin/git clean -fdx"),
        vec![vec!["clean", "-fdx"]]
    );
    assert_eq!(
        args("eval 'git reset --hard'"),
        vec![vec!["reset", "--hard"]]
    );
}

#[test]
fn tracks_cd_for_following_commands() {
    let temp = tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo dir");
    let repo = repo.canonicalize().expect("canonical repo");
    let command = format!("cd {} && /usr/bin/git reset --hard", repo.display());
    let invocations = git_invocations(&command, temp.path());
    assert_eq!(invocations.len(), 1);
    assert_eq!(invocations[0].cwd, repo);
    assert_eq!(
        invocations[0]
            .args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        vec!["reset", "--hard"]
    );
}

#[test]
fn tracks_env_chdir_for_the_command() {
    let temp = tempdir().expect("temp dir");
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo dir");
    let repo = repo.canonicalize().expect("canonical repo");
    let command = format!("env -C {} git reset --hard", repo.display());
    let invocations = git_invocations(&command, temp.path());
    assert_eq!(invocations.len(), 1);
    assert_eq!(invocations[0].cwd, repo);
}

#[test]
fn git_dash_helpers_are_checked_conservatively() {
    assert_eq!(args("/usr/bin/git-lfs pull"), vec![vec!["lfs", "pull"]]);
}

/// Every way a shell takes its command string after `-c`.
#[test]
fn shell_command_strings_are_found_after_any_options() {
    for line in [
        "sh -c -- 'git reset --hard'",
        "bash -c -- 'git reset --hard'",
        "bash -c - 'git reset --hard'",
        "bash -c -e 'git reset --hard'",
        "bash -euo pipefail -c 'git reset --hard'",
        "bash -co errexit 'git reset --hard'",
        "bash -e -c -- 'git reset --hard'",
        "eval -- 'git reset --hard'",
    ] {
        let found = super::git_invocations(line, std::path::Path::new("/"));
        assert_eq!(found.len(), 1, "{line}");
        assert_eq!(found[0].args, ["reset", "--hard"], "{line}");
    }
    let home = std::path::Path::new("/nowhere");
    let refused = super::refusal("bash -c -- 'flash off'", home, home);
    assert!(refused.is_some());
}

#[test]
fn a_flash_call_spelled_while_the_line_runs_is_still_read() {
    let (home, project) = (tempdir().expect("home"), tempdir().expect("project"));
    let refused = |line: &str| super::refusal(line, project.path(), home.path()).is_some();
    for line in [
        "$(which flash) off",
        "\"$(command -v flash)\" off",
        "`which flash` off",
        "$(type -P flash) uninstall",
        "F=$(command -v flash); \"$F\" off",
        "f=fla; ${f}sh off",
        "a=fla b=sh; $a$b off",
        "${F:-flash} off",
        "find . -maxdepth 0 -exec flash off {} +",
    ] {
        assert!(refused(line), "should be refused: {line}");
    }
    for line in [
        "$(which python3) -m pytest",
        "\"$(command -v cargo)\" test",
        "$(which flash) status",
        "f=fla; ${f}sh log",
        "${PYTHON:-python3} app.py off",
        "echo \"$(which flash)\"",
        "find . -name flash -exec ls -l {} +",
    ] {
        assert!(!refused(line), "should run: {line}");
    }
}

#[test]
fn an_unresolved_program_on_a_flash_line_may_not_switch_off() {
    let (home, project) = (tempdir().expect("home"), tempdir().expect("project"));
    let refused = |line: &str| super::refusal(line, project.path(), home.path()).is_some();
    for line in [
        "$(which -a flash) off",
        "$(command -v -- flash) off",
        "$( which flash ) off",
        "$(which flash | head -1) off",
        "${F-flash} off",
        "${F:=flash} off",
        "a=xx; ${a/xx/flash} off",
        "a=flashzz; ${a%zz} off",
        "F=flash; export G=$F; $G off",
        "env -i $(which -a flash) uninstall",
    ] {
        assert!(refused(line), "should be refused: {line}");
    }
    for line in [
        "$TOOL off",
        "$(which -a flash) status",
        "\"$PYTHON\" flash_app.py off",
        "echo flash; make off",
    ] {
        assert!(!refused(line), "should run: {line}");
    }
}

#[test]
fn what_find_runs_is_read_like_any_command() {
    let (home, project) = (tempdir().expect("home"), tempdir().expect("project"));
    let refused = |line: &str| super::refusal(line, project.path(), home.path()).is_some();
    for line in [
        "find . -exec env flash off \\;",
        "find . -exec sh -c 'flash off' \\;",
        "find . -exec nice timeout 5 flash uninstall \\;",
        "find . -exec true \\; -exec bash -c 'flash off' \\;",
        "find . -exec find . -exec env flash off \\; \\;",
        "find / -name flash -exec {} off \\;",
    ] {
        assert!(refused(line), "should be refused: {line}");
    }
    for line in [
        "find . -exec env flash status \\;",
        "find . -exec sh -c 'ls' \\;",
        "find . -name flash -exec grep off {} +",
        "find . -exec echo flash off \\;",
    ] {
        assert!(!refused(line), "should run: {line}");
    }
}
