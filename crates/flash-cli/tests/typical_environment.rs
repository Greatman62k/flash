//! A normal developer machine has an editor, a pager, an askpass program and a
//! `~/.gitconfig` with `core.editor` and `credential.helper`. None of that is a
//! reason to take a checkpoint before `git status`.

#![forbid(unsafe_code)]

use std::fs;
use std::os::unix::process::CommandExt;
use std::process::{Command, Output};

use common::{Machine, assert_success, machine, stderr};

mod common;

/// What a shell on a developer machine usually exports. VS Code sets
/// `GIT_ASKPASS` to a script in the user's own directory.
const TYPICAL: &[(&str, &str)] = &[
    ("EDITOR", "vim"),
    ("VISUAL", "code --wait"),
    ("PAGER", "less"),
    ("GIT_PAGER", "less -FRX"),
    ("LESS", "-FRX"),
    ("GIT_ASKPASS", "/home/dev/.vscode-server/askpass.sh"),
    ("SSH_ASKPASS", "/usr/lib/ssh/ssh-askpass"),
];

const TYPICAL_GITCONFIG: &str = "[core]\n\teditor = /home/dev/bin/my-editor\n\
    [credential]\n\thelper = !gh auth git-credential\n";

/// The Git wrapper run from the workspace with `env` exported and a
/// `~/.gitconfig` holding `gitconfig`.
fn guard_with(machine: &Machine, gitconfig: &str, env: &[(&str, &str)], args: &[&str]) -> Output {
    fs::write(machine.temp.path().join(".gitconfig"), gitconfig).expect("write ~/.gitconfig");
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .arg0("git")
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FLASH_TRUST_DIR", &machine.home);
    for (name, value) in env {
        command.env(name, value);
    }
    command.args(args).output().expect("run guard")
}

/// Checkpoints the command took, counted by comparing the history around it.
fn checkpoints_taken(
    machine: &Machine,
    gitconfig: &str,
    env: &[(&str, &str)],
    args: &[&str],
) -> usize {
    let before = machine.snapshots().len();
    let output = guard_with(machine, gitconfig, env, args);
    assert_success(&output);
    machine.snapshots().len() - before
}

const READ_ONLY: &[&[&str]] = &[
    &["status", "--short"],
    &["status"],
    &["log", "--oneline"],
    &["diff"],
    &["show", "--stat"],
    &["rev-parse", "HEAD"],
    &["ls-files"],
    &["blame", "tracked.txt"],
    &["branch", "--list"],
];

#[test]
fn a_developers_environment_takes_no_checkpoint_for_read_only_commands() {
    let machine = machine();
    machine.write("tracked.txt", "edited");
    for args in READ_ONLY {
        assert_eq!(
            checkpoints_taken(&machine, TYPICAL_GITCONFIG, TYPICAL, args),
            0,
            "git {args:?} took a checkpoint"
        );
    }
}

#[test]
fn an_unusual_editor_or_pager_takes_no_checkpoint_for_read_only_commands() {
    let machine = machine();
    let env = [
        ("EDITOR", "/tmp/not-an-editor"),
        ("PAGER", "sh -c true"),
        ("GIT_PAGER", "diff-so-fancy | less --tabs=4 -RFX"),
        ("LESSOPEN", "| /opt/custom/lesspipe %s"),
    ];
    for args in READ_ONLY {
        assert_eq!(
            checkpoints_taken(&machine, "", &env, args),
            0,
            "git {args:?} took a checkpoint"
        );
    }
}

/// The settings are still seen: a command that can reach a remote is
/// checkpointed because of them. Without this, the tests above could pass
/// because the guard never read the settings at all.
#[test]
fn the_same_settings_still_checkpoint_a_command_that_can_reach_a_remote() {
    let machine = machine();
    let askpass = [("GIT_ASKPASS", "/home/dev/.vscode-server/askpass.sh")];
    assert_eq!(
        checkpoints_taken(&machine, "", &[], &["remote", "update"]),
        0,
        "without the settings a no-op remote update needs no checkpoint"
    );
    assert_eq!(
        checkpoints_taken(&machine, "", &askpass, &["remote", "update"]),
        1,
        "GIT_ASKPASS must checkpoint a command that can ask for a password"
    );
    assert_eq!(
        checkpoints_taken(&machine, TYPICAL_GITCONFIG, &[], &["remote", "update"]),
        1,
        "an unusual credential.helper must checkpoint a command that can use it"
    );
}

#[test]
fn ordinary_credential_helpers_do_not_checkpoint_a_remote_update() {
    let machine = machine();
    for helper in ["store", "cache --timeout=3600", "osxkeychain"] {
        let config = format!("[credential]\n\thelper = {helper}\n");
        assert_eq!(
            checkpoints_taken(&machine, &config, &[], &["remote", "update"]),
            0,
            "credential.helper = {helper}"
        );
    }
}

#[test]
fn a_setting_any_command_can_trigger_still_checkpoints_a_read_only_command() {
    let machine = machine();
    let config = "[core]\n\tfsmonitor = /home/dev/bin/hook\n";
    assert_eq!(
        checkpoints_taken(&machine, config, &[], &["status", "--short"]),
        1,
        "an external fsmonitor hook runs during status"
    );
}

#[test]
fn a_destructive_command_still_checkpoints_in_a_developers_environment() {
    let machine = machine();
    machine.write("tracked.txt", "edited");
    let before = machine.snapshots().len();
    let output = guard_with(&machine, TYPICAL_GITCONFIG, TYPICAL, &["reset", "--hard"]);
    assert_success(&output);
    assert_eq!(machine.read("tracked.txt"), "tracked");
    assert_eq!(machine.snapshots().len() - before, 1, "{}", stderr(&output));
}
