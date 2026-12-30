#![forbid(unsafe_code)]
#![cfg(unix)]

//! Folders a `make` recipe or a `package.json` script goes to, which the line
//! that runs it does not name.

use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};

mod common;

struct Setup {
    machine: common::Machine,
    other: PathBuf,
}

fn setup(files: &[(&str, &str)]) -> Setup {
    let machine = common::machine();
    let other = machine.other_project();
    fs::write(other.join("notes.txt"), "n").expect("write");
    for (name, body) in files {
        let path = machine.workspace.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, body).expect("write");
    }
    Setup { machine, other }
}

impl Setup {
    /// The warning, if any, for an agent's line.
    fn run(&self, command: &str) -> String {
        let payload = json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s",
            "tool_name": "run_in_terminal",
            "tool_input": {"command": command},
            "cwd": self.machine.workspace,
        });
        let output = common::hook_with_stdin(&self.machine, "copilot", &payload.to_string());
        common::assert_success(&output);
        serde_json::from_slice::<Value>(&output.stdout)
            .ok()
            .and_then(|v| v["systemMessage"].as_str().map(ToOwned::to_owned))
            .unwrap_or_default()
    }

    fn saves_other(&self, command: &str) -> bool {
        let before = self.machine.saves_in(&self.other);
        self.run(command);
        self.machine.saves_in(&self.other) > before
    }
}

/// Each line in a fresh setup: the hook remembers where earlier lines went.
fn check(files: &[(&str, &str)], lines: &[&str], saved: bool) {
    let wrong: Vec<&&str> = lines
        .iter()
        .filter(|line| setup(files).saves_other(line) != saved)
        .collect();
    assert!(wrong.is_empty(), "expected saved={saved} for {wrong:?}");
}

const MAKEFILE: &str = "\
SIBLING := ../other

all: build

build:
\techo building

clean:
\t@cd $(SIBLING) && rm -f notes.txt

wipe: clean
\techo wiped

split:
\tcd sub
\tcd ../other && rm -f notes.txt

wrapped:
\t-cd .. && \\
\t  cd other && rm -f notes.txt

recurse:
\t$(MAKE) -C sub away
";

const SUB_MAKEFILE: &str = "away:\n\tcd ../../other && rm -f notes.txt\n";

#[test]
fn a_make_recipe_that_changes_folder_saves_that_project() {
    let files = [("Makefile", MAKEFILE), ("sub/Makefile", SUB_MAKEFILE)];
    check(
        &files,
        &[
            "make clean",
            "gmake clean",
            "make -j 4 clean",
            "make wipe",
            "make split",
            "make wrapped",
            "make recurse",
            "make -C sub",
            "make --directory=sub away",
            "cd sub && make away",
            "make -C sub -f Makefile away",
        ],
        true,
    );
}

#[test]
fn a_target_that_is_not_run_saves_nothing_more() {
    let files = [("Makefile", MAKEFILE)];
    check(&files, &["make", "make build", "echo hi"], false);
}

#[test]
fn a_default_target_an_include_and_a_pattern_rule_are_followed() {
    let by_default = [("Makefile", "go:\n\tcd ../other && rm -f notes.txt\n")];
    check(&by_default, &["make"], true);
    let included = [
        ("Makefile", "include rules.mk\n"),
        ("rules.mk", "go:\n\tcd ../other && rm -f notes.txt\n"),
    ];
    check(&included, &["make go"], true);
    let pattern = [("Makefile", "%.done:\n\tcd ../other && rm -f notes.txt\n")];
    check(&pattern, &["make a.done"], true);
    let given = [("Makefile", "go:\n\tcd $(DIR) && rm -f notes.txt\n")];
    check(&given, &["make go DIR=../other"], true);
}

const PACKAGE: &str = r#"{
  "scripts": {
    "clean": "cd ../other && rm -f notes.txt",
    "test": "cd ../other && rm -f notes.txt",
    "prebuild": "cd ../other && rm -f notes.txt",
    "build": "echo building",
    "all": "npm run clean",
    "lint": "echo lint"
  }
}"#;

#[test]
fn a_package_script_that_changes_folder_saves_that_project() {
    let files = [("package.json", PACKAGE), ("src/a.js", "")];
    check(
        &files,
        &[
            "npm run clean",
            "npm run-script clean",
            "npm test",
            "npm run build",
            "npm run all",
            "pnpm clean",
            "pnpm run clean",
            "yarn clean",
            "yarn run clean",
            "bun run clean",
            "cd src && npm run clean",
        ],
        true,
    );
}

#[test]
fn a_package_script_named_from_elsewhere_is_read_there() {
    let package = r#"{"scripts": {"clean": "cd ../../other && rm -f notes.txt",
        "postinstall": "cd ../../other && rm -f notes.txt"}}"#;
    let files = [("web/package.json", package)];
    check(
        &files,
        &[
            "npm --prefix web run clean",
            "npm run clean --prefix=web",
            "pnpm -C web clean",
            "yarn --cwd web clean",
            "cd web && npm ci",
            "cd web && yarn",
        ],
        true,
    );
}

#[test]
fn a_package_script_that_is_not_run_saves_nothing_more() {
    let files = [("package.json", PACKAGE)];
    check(
        &files,
        &["npm run lint", "npm run missing", "pnpm lint", "npm view x"],
        false,
    );
}

#[test]
fn a_recipe_going_somewhere_unknown_is_warned_about_and_not_refused() {
    let files = [(
        "Makefile",
        "go:\n\tcd \"$$(cat where)\" && rm -f notes.txt\n\tflash off\n",
    )];
    let warning = setup(&files).run("make go");
    // A refusal carries its reason elsewhere, so this is also not one.
    assert!(warning.contains("could not work out"), "{warning}");
}

#[test]
fn what_a_recipe_or_a_script_runs_is_followed_too() {
    let script = [
        (
            "package.json",
            r#"{"scripts": {"clean": "./tools/clean.sh"}}"#,
        ),
        (
            "tools/clean.sh",
            "#!/bin/sh\ncd ../other && rm -f notes.txt\n",
        ),
    ];
    check(&script, &["npm run clean"], true);
    let program = [
        ("Makefile", "clean:\n\tpython3 clean.py\n"),
        (
            "clean.py",
            "import os\nos.chdir('../other')\nos.remove('notes.txt')\n",
        ),
    ];
    check(&program, &["make clean"], true);
}

#[test]
fn what_a_target_needs_is_followed_through_its_variables() {
    let makefile = "\
STEPS = first
SOURCES = a.c

all: $(STEPS) $(SOURCES:.c=.o)

build: DIR = ../other
build:
\tcd $(DIR) && $(RM) notes.txt

first:
\tcd ../other && rm -f notes.txt
";
    let files = [("Makefile", makefile)];
    check(&files, &["make all", "make"], true);
}

#[test]
fn a_rule_that_needs_ever_longer_names_does_not_hold_up_the_hook() {
    let files = [("Makefile", "%: %.x %.y\n\techo $@\n")];
    let setup = setup(&files);
    let started = std::time::Instant::now();
    setup.run("make anything");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}
