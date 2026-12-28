#![forbid(unsafe_code)]

//! Shell lines that reach into a project they do not run in.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::json;

mod common;

fn hook(machine: &common::Machine, cwd: &Path, line: &str) -> Output {
    let input = json!({
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": line }
    })
    .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .args(["hook", "--agent", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flash hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write hook input");
    child.wait_with_output().expect("wait for flash hook")
}

/// Two projects side by side under one folder, `projects/`, with `other` not
/// yet known to Flash.
struct Pair {
    machine: common::Machine,
    other: PathBuf,
}

fn pair() -> Pair {
    let machine = common::machine();
    let other = machine.temp.path().join("projects/other");
    fs::create_dir_all(&other).expect("dirs");
    common::new_repo(&other);
    fs::create_dir_all(other.join("src")).expect("dirs");
    fs::write(other.join("src/lib.rs"), "other code").expect("write");
    // What `flash setup` leaves, without which the hook enrols nothing.
    fs::write(machine.home.join("env.sh"), b"").expect("set up");
    Pair { machine, other }
}

impl Pair {
    /// The labels in the other project's history.
    fn other_log(&self) -> String {
        common::stdout(&self.machine.flash_in(&self.other, "none", &["log"]))
    }

    /// Run `line` from the first project and check that the other one was
    /// saved under that line first.
    fn assert_saves_other(&self, line: &str) {
        let output = hook(&self.machine, &self.machine.workspace, line);
        common::assert_success(&output);
        let log = self.other_log();
        assert!(log.contains("agent: "), "{line}\nlog: {log}");
    }

    /// `line` with `{other}` replaced by the other project's full path.
    fn line(&self, line: &str) -> String {
        line.replace("{other}", &self.other.display().to_string())
    }
}

fn check_each(lines: &[&str]) {
    for line in lines {
        let pair = pair();
        pair.assert_saves_other(&pair.line(line));
    }
}

#[test]
fn a_full_path_into_another_project_saves_it() {
    check_each(&[
        "rm -rf {other}/src",
        "rm -rf {other}",
        "mv {other}/src/lib.rs lib.rs",
        "truncate -s 0 {other}/src/lib.rs",
        "find {other} -name '*.rs' -delete",
        "sed -i s/code/x/ {other}/src/lib.rs",
        "rm -rf {other}/*",
        "sudo rm -rf {other}/src",
        "bash -c 'rm -rf {other}/src'",
        "make -C {other} clean",
        "cargo clean --manifest-path={other}/Cargo.toml",
        "dd if=/dev/zero of={other}/src/lib.rs",
        "bash cleanup.sh {other}",
        "bash -c 'rm -rf \"$1\"' _ {other}/src",
    ]);
}

#[test]
fn a_redirect_into_another_project_saves_it() {
    check_each(&[
        "echo gone > {other}/src/lib.rs",
        "echo gone >> {other}/src/lib.rs",
        "> {other}/src/lib.rs",
        "cat tracked.txt 2> {other}/errors.log",
        "printf x &> {other}/src/new.rs",
    ]);
}

#[test]
fn a_path_from_the_home_folder_or_the_parent_saves_it() {
    check_each(&[
        "rm -rf ~/projects/other/src",
        "rm -rf $HOME/projects/other/src",
        "rm -rf \"${HOME}/projects/other/src\"",
        "cd $HOME/projects/other && rm -rf src",
        "rm -rf ../projects/other/src",
    ]);
}

#[test]
fn a_path_the_line_works_out_later_saves_it() {
    check_each(&[
        "find {other} -type f | xargs rm",
        "rm $(find {other} -name lib.rs)",
        "D={other}; rm -rf \"$D/src\"",
        "for f in {other}/src/*; do rm \"$f\"; done",
    ]);
}

#[test]
fn a_path_inside_interpreter_code_saves_it() {
    check_each(&[
        "python3 -c \"import shutil; shutil.rmtree('{other}/src')\"",
        "node -e 'require(\"fs\").rmSync(\"{other}/src\", {recursive: true})'",
        "python3 - <<'EOF'\nimport shutil\nshutil.rmtree('{other}/src')\nEOF",
    ]);
}

#[test]
fn deleting_a_folder_of_projects_saves_the_known_ones_inside_it() {
    let pair = pair();
    pair.assert_saves_other(&pair.line("cd {other} && make"));
    let projects = pair.other.parent().expect("parent").display().to_string();
    for line in [format!("rm -rf {projects}"), format!("rm -rf {projects}/*")] {
        let before = pair.other_log().matches("agent: ").count();
        common::assert_success(&hook(&pair.machine, &pair.machine.workspace, &line));
        let after = pair.other_log().matches("agent: ").count();
        assert_eq!(after, before + 1, "{line}");
    }
}

/// A pattern or a variable in a file name reaches only what it could match.
#[test]
fn a_pattern_reaches_only_the_projects_it_could_match() {
    let pair = pair();
    pair.assert_saves_other(&pair.line("cd {other} && make"));
    let projects = pair.other.parent().expect("parent").display().to_string();
    for (line, saves) in [
        ("rm -f ~/*.log", 0),
        ("echo x > ~/run-$STAMP.log", 0),
        ("export LOG=$HOME/run-${STAMP}.log", 0),
        ("rm -rf PROJECTS/x*", 0),
        ("rm -rf PROJECTS/oth*", 1),
        ("rm -rf PROJECTS/{other,gone}", 1),
        ("rm -rf PROJECTS/o?her/src", 1),
        // Not `~/*`: this fixture's Flash home is a visible folder there, and
        // removing it is refused (`agent_hook_switch_off.rs`).
        ("rm -rf ~/proj*", 1),
        ("rm -rf PROJECTS/$NAME", 1),
    ] {
        let line = line.replace("PROJECTS", &projects);
        let before = pair.other_log().matches("agent: ").count();
        common::assert_success(&hook(&pair.machine, &pair.machine.workspace, &line));
        let after = pair.other_log().matches("agent: ").count();
        assert_eq!(after - before, saves, "{line}");
    }
}

/// Writing prose that holds `~` or `/` is not a change to every project.
#[test]
fn a_here_document_mentioning_home_saves_no_other_project() {
    let pair = pair();
    pair.assert_saves_other(&pair.line("cd {other} && make"));
    let before = pair.other_log().matches("agent: ").count();
    let line = "cat > notes.md <<'EOF'\nInstall to ~ and / or elsewhere.\nEOF";

    common::assert_success(&hook(&pair.machine, &pair.machine.workspace, line));

    assert_eq!(pair.other_log().matches("agent: ").count(), before);
}

/// Reading another project, or naming it in text, costs it nothing.
#[test]
fn a_line_that_cannot_change_the_other_project_leaves_it_alone() {
    for line in [
        "cat {other}/src/lib.rs",
        "grep -r code {other} | head",
        "cat {other}/src/lib.rs > copy.rs",
        "echo {other} > note.txt",
        "git -C {other} status",
        "rm -rf scratch",
        "echo x > {other}-notes.txt",
    ] {
        let pair = pair();
        common::assert_success(&hook(
            &pair.machine,
            &pair.machine.workspace,
            &pair.line(line),
        ));
        assert!(!pair.other_log().contains("agent: "), "{line}");
    }
}

#[test]
fn undo_in_the_other_project_brings_back_what_was_deleted() {
    let pair = pair();
    pair.assert_saves_other(&pair.line("rm -rf {other}/src"));
    fs::remove_dir_all(pair.other.join("src")).expect("rm");

    let output = pair
        .machine
        .flash_in(&pair.other, "none", &["undo", "--yes"]);

    common::assert_success(&output);
    let restored = fs::read_to_string(pair.other.join("src/lib.rs")).expect("restored");
    assert_eq!(restored, "other code");
}

#[test]
fn a_line_is_blocked_when_the_other_project_cannot_be_saved() {
    let pair = pair();
    let status = Command::new("mkfifo")
        .arg(pair.other.join("pipe"))
        .status()
        .expect("run mkfifo");
    assert!(status.success());

    let line = pair.line("rm -rf {other}/src");
    let output = hook(&pair.machine, &pair.machine.workspace, &line);

    assert_eq!(output.status.code(), Some(2));
    assert!(common::stderr(&output).contains("BLOCKED"));
}
