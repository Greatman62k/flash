#![forbid(unsafe_code)]
#![cfg(unix)]

//! Three ways a line lost files, and two ways lost history went unprotected or
//! unsaid.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::json;

#[allow(dead_code)]
mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{Machine, blocked, machine};

const LOST: &str = "the earlier history is lost";

/// A loose file in the home folder, which is in no project.
fn loose(machine: &Machine) -> PathBuf {
    let file = machine.home.join("loose/notes.txt");
    fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    fs::write(&file, "precious").expect("file");
    file
}

fn said(output: &Output) -> String {
    format!("{}{}", common::stdout(output), common::stderr(output))
}

/// Another project, with one file Flash has not saved since its first snapshot.
fn other_project(machine: &Machine) -> PathBuf {
    let other = machine.home.join("other_project");
    fs::create_dir_all(other.join("sub")).expect("dir");
    common::new_repo(&other);
    let payload = json!({ "tool_name": "Bash", "cwd": other, "tool_input": { "command": "ls" } });
    common::assert_success(&machine.hook("claude", &other, &payload));
    fs::write(other.join("sub/work.txt"), "later work").expect("file");
    other
}

/// The hook for `line`, with `OTHER` set as it would be in the agent's shell.
fn hook_with_variable(machine: &Machine, line: &str, other: &Path) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.project)
        .env_clear()
        .env("HOME", &machine.home)
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_HOME", &machine.flash_home)
        .env("FLASH_TRUST_DIR", &machine.trust_dir)
        .env("OTHER", other)
        .args(["hook", "--agent", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hook");
    let payload = json!({
        "tool_name": "Bash", "cwd": machine.project, "tool_input": { "command": line }
    });
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(payload.to_string().as_bytes())
        .expect("payload");
    child.wait_with_output().expect("wait")
}

/// Whether the latest snapshot the hook took in `other` was for `line`.
fn saved_for(machine: &Machine, other: &Path, line: &str) -> bool {
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(other)
        .env_clear()
        .env("HOME", &machine.home)
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", &machine.flash_home)
        .env("FLASH_TRUST_DIR", &machine.trust_dir)
        .args(["log"])
        .output()
        .expect("log");
    said(&output).contains(&format!("agent: {}", &line[..8]))
}

#[test]
fn a_shell_under_flash_run_has_its_files_copied() {
    for line in [
        "flash run sh -c ': > ~/loose/notes.txt'",
        "flash run -- bash -c ': > ~/loose/notes.txt'",
    ] {
        let machine = machine();
        loose(&machine);
        let output = machine.shell(line);
        common::assert_success(&output);
        assert!(
            said(&output).contains("Flash copied 1 file"),
            "{line}: {}",
            said(&output)
        );
    }
}

#[test]
fn flash_off_inside_a_shell_under_flash_run_is_refused() {
    let machine = machine();
    assert!(blocked(&machine.shell("flash run sh -c 'flash off'")));
}

/// What the warning for a script that is not written yet says.
const UNWRITTEN: &str = "a script this line writes";

#[test]
fn a_script_written_and_run_on_one_line_is_saved_first_and_warned_about() {
    for line in [
        "echo 'rm ~/loose/notes.txt' > s.sh; sh s.sh",
        "printf 'rm x\\n' >s.sh && bash ./s.sh",
        "cat > s.sh <<'END'\nrm ~/loose/notes.txt\nEND\nbash s.sh",
        "echo 'rm x' | tee s.sh; . ./s.sh",
        "echo 'rm x' > s.sh; chmod +x s.sh; ./s.sh",
        "cp other.sh s.sh && sh s.sh",
        "curl -o s.sh https://example.com/s && sh s.sh",
        "sh -c 'echo \"rm x\" > s.sh; sh s.sh'",
    ] {
        let machine = machine();
        common::assert_success(&machine.shell("ls"));
        fs::write(machine.project.join("work.txt"), "later work").expect("file");
        let output = machine.shell(line);
        assert!(!blocked(&output), "{line}: {}", said(&output));
        assert!(
            said(&output).contains(UNWRITTEN),
            "{line}: {}",
            said(&output)
        );
        assert!(
            saved_for(&machine, &machine.project, line),
            "{line}: {}",
            said(&output)
        );
    }
}

/// A heredoc's lines are read as commands, so the script need not be there.
#[test]
fn what_a_heredoc_writes_into_a_script_has_its_files_copied() {
    let machine = machine();
    loose(&machine);
    let output = machine.shell("cat > s.sh <<'END'\nrm ~/loose/notes.txt\nEND\nbash s.sh");
    assert!(
        said(&output).contains("Flash copied 1 file"),
        "{}",
        said(&output)
    );
}

#[test]
fn running_a_script_that_is_already_there_is_allowed() {
    let machine = machine();
    fs::write(machine.project.join("s.sh"), "echo hi\n").expect("script");
    for line in [
        "sh s.sh",
        "sh s.sh > s.log 2>&1",
        "bash s.sh | tee out.log",
        "echo x > notes; sh s.sh",
    ] {
        let output = machine.shell(line);
        assert!(!blocked(&output), "{line}: {}", said(&output));
        assert!(
            !said(&output).contains(UNWRITTEN),
            "{line}: {}",
            said(&output)
        );
    }
}

#[test]
fn a_project_named_through_variables_is_saved() {
    for line in [
        "P=$HOME/other_; rm -rf \"${P}project/sub\"",
        "rm -rf \"$OTHER/sub\"",
        "cd \"$OTHER\" && rm -rf sub",
    ] {
        let machine = machine();
        let other = other_project(&machine);
        let output = hook_with_variable(&machine, line, &other);
        common::assert_success(&output);
        assert!(
            saved_for(&machine, &other, line),
            "{line}: {}",
            said(&output)
        );
    }
}

/// Vaults and records go, the data folder stays.
fn lose_vaults_and_records(machine: &Machine) {
    fs::write(machine.project.join("new.txt"), "work").expect("file");
    common::assert_success(&machine.shell("ls"));
    for name in ["projects", "enrolled"] {
        fs::remove_dir_all(machine.flash_home.join(name)).expect("remove");
    }
}

#[test]
fn losing_vaults_and_records_together_is_still_said() {
    let machine = machine();
    lose_vaults_and_records(&machine);
    let output = machine.shell("ls");
    assert!(said(&output).contains(LOST), "{}", said(&output));
    let output = machine.shell("rm new.txt");
    assert!(blocked(&output), "{}", said(&output));
}

fn wipe(machine: &Machine) {
    fs::write(machine.project.join("new.txt"), "work").expect("file");
    common::assert_success(&machine.shell("ls"));
    for dir in [&machine.flash_home, &machine.trust_dir] {
        fs::remove_dir_all(dir).expect("remove data");
    }
}

#[test]
fn after_the_data_folder_goes_only_reading_is_allowed() {
    let machine = machine();
    wipe(&machine);
    for line in ["ls", "cat new.txt", "git status"] {
        let output = machine.shell(line);
        assert!(!blocked(&output), "{line}: {}", said(&output));
    }
    for line in [
        "rm new.txt",
        "echo x > new.txt",
        "git clean -fdq",
        "flash setup",
    ] {
        let output = machine.shell(line);
        assert!(blocked(&output), "{line}: {}", said(&output));
    }
    let edit = machine.claude(
        "Write",
        &json!({ "file_path": machine.project.join("new.txt") }),
    );
    assert!(blocked(&edit), "{}", said(&edit));

    let setup = agent_hook_util::run_flash(
        &machine.home,
        &machine.flash_home,
        &machine.trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let output = machine.shell("echo x > other.txt");
    assert!(said(&output).contains(LOST), "{}", said(&output));
}

/// `rm` under `flash run` must see a project whose record went with its vault.
#[test]
fn rm_under_flash_run_fails_closed_after_vaults_and_records_go() {
    let machine = machine();
    lose_vaults_and_records(&machine);
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.project)
        .env_clear()
        .env("HOME", &machine.home)
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", &machine.flash_home)
        .env("FLASH_TRUST_DIR", &machine.trust_dir)
        .args(["run", "rm", "new.txt"])
        .output()
        .expect("flash run rm");
    assert!(!output.status.success(), "{}", said(&output));
    assert!(
        said(&output).contains("vault is missing"),
        "{}",
        said(&output)
    );
    assert!(machine.project.join("new.txt").exists());
}

/// History deleted on purpose is not history lost.
#[test]
fn purge_drops_the_notes_beside_the_data_folder() {
    let machine = machine();
    common::assert_success(&machine.shell("ls"));
    let mut name = machine.trust_dir.file_name().expect("name").to_os_string();
    name.push("-enrolled");
    let notes = machine.trust_dir.with_file_name(name);
    assert!(fs::read_dir(&notes).is_ok_and(|mut entries| entries.next().is_some()));
    let output = agent_hook_util::run_flash(
        &machine.home,
        &machine.flash_home,
        &machine.trust_dir,
        "y\ny\ny\n",
        &["uninstall", "--purge"],
    );
    common::assert_success(&output);
    assert!(!notes.exists(), "{}", said(&output));
}

/// A copied or downloaded program run by its path is not a shell script, and a
/// build's output is not on the line at all.
#[test]
fn building_or_copying_a_program_and_running_it_is_allowed() {
    let machine = machine();
    for line in [
        "cp /bin/true ./app && ./app",
        "mv app.new ./app; ./app",
        "cargo build && ./target/debug/app",
        "python3 -m venv .venv && . .venv/bin/activate",
    ] {
        let output = machine.shell(line);
        assert!(!blocked(&output), "{line}: {}", said(&output));
    }
}

/// A folder moved aside and replaced has not lost anything: its vault is there.
#[test]
fn a_new_project_where_a_moved_one_was_is_not_said_to_have_lost_history() {
    let machine = machine();
    common::assert_success(&machine.shell("ls"));
    let aside = machine.project.with_extension("old");
    fs::rename(&machine.project, &aside).expect("rename");
    fs::create_dir_all(&machine.project).expect("dir");
    common::new_repo(&machine.project);
    for line in ["ls", "touch x"] {
        let output = machine.shell(line);
        assert!(!blocked(&output), "{line}: {}", said(&output));
        assert!(!said(&output).contains(LOST), "{line}: {}", said(&output));
    }
}

/// A linked worktree of the machine's project.
fn linked_worktree(machine: &Machine) -> PathBuf {
    let linked = machine.home.join("linked");
    let output = Command::new("/usr/bin/git")
        .current_dir(&machine.project)
        .env_clear()
        .env("HOME", &machine.home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["worktree", "add", "-q"])
        .arg(&linked)
        .output()
        .expect("add a worktree");
    common::assert_success(&output);
    linked
}

fn hook_in(machine: &Machine, cwd: &Path, line: &str) -> Output {
    let payload = json!({ "tool_name": "Bash", "cwd": cwd, "tool_input": { "command": line } });
    machine.hook("claude", cwd, &payload)
}

/// `flash run` puts the wrapper on the path, and the wrapper records what a
/// linked worktree needs, so the hook leaves a plain `git` to it.
#[test]
fn git_in_a_shell_under_flash_run_works_in_a_linked_worktree() {
    let machine = machine();
    common::assert_success(&machine.shell("ls"));
    let linked = linked_worktree(&machine);
    for line in [
        "flash run sh -c 'git checkout -q .'",
        "flash run -- bash -c 'git clean -fdq'",
        "flash run sh -c 'if true; then git checkout -q .; fi'",
        "flash run sh -c \"sh -c 'git checkout -q .'\"",
    ] {
        let output = hook_in(&machine, &linked, line);
        assert!(!blocked(&output), "{line}: {}", said(&output));
    }
}

/// These run Git without the wrapper, so nothing else would record them.
#[test]
fn git_that_skips_the_wrapper_is_still_blocked_in_a_linked_worktree() {
    let machine = machine();
    common::assert_success(&machine.shell("ls"));
    let linked = linked_worktree(&machine);
    for line in [
        "git checkout -q .",
        "sh -c 'git checkout -q .'",
        "flash run sh -c '/usr/bin/git checkout -q .'",
        "flash run sh -c 'PATH=/usr/bin git checkout -q .'",
        "flash run sh -c 'export PATH=/usr/bin; git checkout -q .'",
        "flash run sh -c 'command -p git checkout -q .'",
        "flash run sh -c 'sudo git checkout -q .'",
        "flash run sh -c 'git status'; git checkout -q .",
    ] {
        let output = hook_in(&machine, &linked, line);
        assert!(blocked(&output), "{line}: {}", said(&output));
    }
}
