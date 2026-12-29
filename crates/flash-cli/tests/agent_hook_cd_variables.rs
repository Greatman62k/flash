#![forbid(unsafe_code)]

//! `cd "$D"` goes where the line set `D`. A folder that cannot be worked out is
//! said, when something is then removed from it.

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

#[test]
fn a_cd_through_a_variable_saves_the_project_it_goes_to() {
    for line in [
        "D=$HOME; cd $D && rm -rf projects/other/src",
        "D={other}; cd \"$D\" && rm -rf src",
        "D={other}; cd ${D}/src && rm lib.rs",
        "export D={other}; cd $D; rm -rf src",
        "A=$HOME/projects; B=\"$A/other\"; cd $B && rm -rf src",
        "D=~/projects/other; pushd $D; rm -rf src; popd",
        "cd {other}; D=$PWD; cd /; cd $D && rm -rf src",
        "export D={other}; sh -c 'cd \"$D\" && rm -rf src'",
        "D={other} sh -c 'cd \"$D\" && rm -rf src'",
        "D={other}; if true; then cd $D && rm -rf src; fi",
        "D={other}; (cd $D && rm -rf src)",
    ] {
        let pair = pair();
        pair.assert_saves_other(&pair.line(line));
    }
}

fn said(line: &str) -> String {
    let pair = pair();
    let output = hook(&pair.machine, &pair.machine.workspace, line);
    common::assert_success(&output);
    common::stdout(&output)
}

#[test]
fn a_removal_after_an_unknown_cd_is_said() {
    for line in [
        "cd $NOWHERE && rm -rf src",
        "D=$(cat where); cd $D && rm -rf src",
        "D=`cat where`; cd \"$D/src\" && rm lib.rs",
        "D=/tmp; read D; cd $D; rm -rf src",
        "for d in a b; do cd $d; rm lib.rs; done",
        "D=/tmp; sh -c 'cd $D; rm lib.rs'",
        "D=/tmp; D+=/x$N; cd $D && mv a b",
        "cd \"$(cat where)\" && echo gone > lib.rs",
    ] {
        let said = said(line);
        assert!(said.contains("could not work out"), "{line}: {said}");
    }
}

#[test]
fn an_unknown_cd_with_nothing_removed_is_quiet() {
    for line in [
        "cd $NOWHERE && ls",
        "cd \"$(git rev-parse --show-toplevel)\" && cargo build",
        "D=build; cd $D && rm -rf out",
        "rm -rf out; cd $NOWHERE && ls",
    ] {
        let said = said(line);
        assert!(!said.contains("could not work out"), "{line}: {said}");
    }
}
