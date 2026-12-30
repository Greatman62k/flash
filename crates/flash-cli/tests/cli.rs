#![forbid(unsafe_code)]

use std::process::Command;

fn flash() -> Command {
    Command::new(env!("CARGO_BIN_EXE_flash"))
}

#[test]
fn help_and_version_succeed() {
    let help = flash().arg("--help").output().expect("run flash --help");
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("Instant undo for your whole workspace"));
    assert!(stdout.contains("daemon"));

    let version = flash()
        .arg("--version")
        .output()
        .expect("run flash --version");
    assert!(version.status.success());
    let stdout = String::from_utf8_lossy(&version.stdout);
    assert!(stdout.starts_with("flash "));
}

#[test]
fn daemon_command_has_help() {
    let output = flash()
        .args(["daemon", "--help"])
        .output()
        .expect("run flash daemon --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("background watcher daemon"));
}

#[test]
fn keeper_client_commands_require_an_expected_keeper_uid() {
    for command in ["push", "list", "restore"] {
        let help = flash()
            .args(["keeper", command, "--help"])
            .output()
            .expect("run keeper command help");
        assert!(help.status.success());
        let text = String::from_utf8_lossy(&help.stdout);
        assert!(text.contains("--keeper-uid <UID>"), "{command}: {text}");
    }
    let missing = flash()
        .args(["keeper", "list", "--socket", "/tmp/keeper.sock"])
        .output()
        .expect("run keeper list without uid");
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("--keeper-uid"));
}

#[cfg(unix)]
#[test]
fn git_argv0_selects_the_guard() {
    use std::os::unix::process::CommandExt;

    let temp = tempfile::tempdir().expect("create temp dir");
    let output = flash()
        .arg0("git")
        .env("FLASH_HOME", temp.path())
        .output()
        .expect("run as git");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("saved real Git path missing or invalid was unavailable"),
        "{stderr}"
    );
    assert!(stderr.contains("the record was updated"), "{stderr}");
}

#[test]
fn no_args_shows_usage_and_fails() {
    let output = flash().output().expect("run flash");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Usage: flash"));
}

#[test]
fn setup_command_exposes_system_flag() {
    let output = flash()
        .args(["setup", "--help"])
        .output()
        .expect("run flash setup --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--system"), "{stdout}");
    assert!(stdout.contains("--no-service"), "{stdout}");
    assert!(stdout.contains("--system-home"), "{stdout}");
}

#[test]
fn system_home_requires_no_service() {
    let output = flash()
        .args(["setup", "--system-home"])
        .output()
        .expect("run invalid flash setup");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--no-service"), "{stderr}");
}

#[test]
fn agent_instructions_print_markdown_without_ansi() {
    let output = flash()
        .arg("agent-instructions")
        .output()
        .expect("run flash agent-instructions");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("last guarded Git command"), "{stdout}");
    assert!(stdout.contains("flash log <path>"), "{stdout}");
    assert!(stdout.contains("flash restore <id> <path>"), "{stdout}");
    assert!(stdout.contains("flash restore <id> --yes"), "{stdout}");
    assert!(stdout.contains("flash run -- <command>"), "{stdout}");
    assert!(stdout.contains("/usr/bin/git"), "{stdout}");
    assert!(stdout.contains("not a security boundary"), "{stdout}");
    assert!(
        !stdout.contains('\x1b'),
        "piped output must stay plain: {stdout}"
    );
}

#[test]
fn uninstall_command_exposes_flags_and_rejects_system_with_purge() {
    let help = flash()
        .args(["uninstall", "--help"])
        .output()
        .expect("run flash uninstall --help");
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    for flag in ["--system", "--system-home", "--purge", "--yes", "--binary"] {
        assert!(stdout.contains(flag), "{stdout}");
    }
    let invalid = flash()
        .args(["uninstall", "--system", "--purge"])
        .output()
        .expect("run invalid flash uninstall");
    assert_eq!(invalid.status.code(), Some(2));
    let yes_without_purge = flash()
        .args(["uninstall", "--yes"])
        .output()
        .expect("run invalid flash uninstall");
    assert_eq!(yes_without_purge.status.code(), Some(2));
    let system_with_binary = flash()
        .args(["uninstall", "--system", "--binary"])
        .output()
        .expect("run invalid flash uninstall");
    assert_eq!(system_with_binary.status.code(), Some(2));
}

#[test]
fn main_help_points_to_per_command_help_and_lists_option_variants() {
    let help = flash().arg("--help").output().expect("run flash --help");
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("flash <command> --help"), "{stdout}");
    assert!(stdout.contains("flash help <command>"), "{stdout}");
    assert!(stdout.contains("flash setup --system"), "{stdout}");
    assert!(
        stdout.contains("flash uninstall --purge --binary"),
        "{stdout}"
    );
    assert!(stdout.contains("flash restore"), "{stdout}");
}

#[test]
fn help_subcommand_shows_each_commands_options() {
    let help = flash().arg("help").output().expect("run flash help");
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("flash setup:"), "{stdout}");
    assert!(stdout.contains("flash uninstall:"), "{stdout}");

    for command in [
        "setup",
        "run",
        "on",
        "off",
        "checkpoint",
        "log",
        "restore",
        "undo",
        "status",
        "doctor",
        "daemon",
        "hook",
        "allow-once",
        "agent-instructions",
        "uninstall",
    ] {
        let output = flash()
            .args(["help", command])
            .output()
            .expect("run flash help <command>");
        assert!(
            output.status.success(),
            "flash help {command} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("Usage: flash"), "{command}: {text}");
    }

    let setup = flash()
        .args(["help", "setup"])
        .output()
        .expect("setup help");
    let setup_text = String::from_utf8_lossy(&setup.stdout);
    for flag in ["--system", "--no-service", "--system-home"] {
        assert!(setup_text.contains(flag), "{setup_text}");
    }
    let uninstall = flash()
        .args(["help", "uninstall"])
        .output()
        .expect("uninstall help");
    let uninstall_text = String::from_utf8_lossy(&uninstall.stdout);
    for flag in ["--purge", "--binary", "--system", "--system-home"] {
        assert!(uninstall_text.contains(flag), "{uninstall_text}");
    }
    let restore = flash()
        .args(["help", "restore"])
        .output()
        .expect("restore help");
    let restore_text = String::from_utf8_lossy(&restore.stdout);
    for flag in ["--at", "--to", "--in-place", "--exact", "--json"] {
        assert!(restore_text.contains(flag), "{restore_text}");
    }
}

#[test]
fn main_help_lists_each_commands_flags() {
    let help = flash().arg("--help").output().expect("run flash --help");
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    for flag in [
        "--system",
        "--no-service",
        "--system-home",
        "--at",
        "--to",
        "--in-place",
        "--exact",
        "--yes",
        "--json",
        "--force",
        "--purge",
        "--binary",
    ] {
        assert!(
            stdout.contains(flag),
            "main help must list {flag} in:\n{stdout}"
        );
    }
    for command in [
        "setup:",
        "restore:",
        "undo:",
        "log:",
        "status:",
        "doctor:",
        "uninstall:",
    ] {
        assert!(
            stdout.contains(command),
            "main help must show the {command} section in:\n{stdout}"
        );
    }
}
