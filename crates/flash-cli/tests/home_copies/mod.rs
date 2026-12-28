//! Running the hook and `flash home` on a stand-in machine.

use std::fs;
use std::path::Path;

use serde_json::json;

#[allow(unused_imports)] // Not every test file refuses anything.
pub(crate) use crate::agent_hook_machine::blocked;
pub(crate) use crate::agent_hook_machine::{Machine, machine};
use crate::{agent_hook_util, common};

/// Run `line` through the hook as Claude Code would, from `cwd` under home.
pub(crate) fn hook(machine: &Machine, cwd: &str, line: &str) -> String {
    let cwd = machine.home.join(cwd);
    let payload = json!({
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": machine.line(line) }
    });
    let output = machine.hook("claude", &cwd, &payload);
    common::assert_success(&output);
    common::stdout(&output)
}

pub(crate) fn flash(machine: &Machine, args: &[&str]) -> String {
    let output = agent_hook_util::run_flash(
        &machine.home,
        &machine.flash_home,
        &machine.trust_dir,
        "y\n",
        args,
    );
    common::assert_success(&output);
    common::stdout(&output)
}

/// Put back every listed copy.
pub(crate) fn restore_all(machine: &Machine) {
    let listed = flash(machine, &["home"]);
    let ids: Vec<&str> = listed
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| word.len() == 64)
        .collect();
    assert!(!ids.is_empty(), "{listed}");
    for id in ids {
        flash(machine, &["home", "restore", id, "--yes"]);
    }
}

pub(crate) fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| format!("<{error}>"))
}
