//! A home folder with Flash set up for every agent, and calls to its hooks.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

use crate::{agent_hook_util, common};

pub struct Machine {
    pub _temp: tempfile::TempDir,
    pub home: PathBuf,
    pub flash_home: PathBuf,
    pub trust_dir: PathBuf,
    pub project: PathBuf,
}

/// Flash set up for every agent that keeps a hook file in the home folder.
pub fn machine() -> Machine {
    machine_with_store(None)
}

/// `store` puts the Flash home in the home folder under that name.
pub fn machine_with_store(store: Option<&str>) -> Machine {
    let (temp, home, mut flash_home, trust_dir) = agent_hook_util::temp_setup();
    if let Some(name) = store {
        flash_home = home.join(name);
        fs::create_dir_all(&flash_home).expect("store");
    }
    for dir in [
        ".claude",
        ".codex",
        ".gemini/config",
        ".copilot",
        ".cursor",
        ".qwen",
        ".kiro",
        ".config/crush",
        ".factory",
        ".config/amp",
        ".grok",
        ".hermes",
        ".config/opencode",
    ] {
        fs::create_dir_all(home.join(dir)).expect("agent dir");
    }
    // Gemini CLI is told apart from Antigravity by its settings file.
    fs::write(home.join(".gemini/settings.json"), "{}\n").expect("gemini settings");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let project = home.join("project");
    fs::create_dir_all(&project).expect("project");
    common::new_repo(&project);
    Machine {
        _temp: temp,
        home,
        flash_home,
        trust_dir,
        project,
    }
}

impl Machine {
    pub fn hook(&self, agent: &str, cwd: &Path, payload: &Value) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
            .current_dir(cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("FLASH_HOME", &self.flash_home)
            .env("FLASH_TRUST_DIR", &self.trust_dir)
            .args(["hook", "--agent", agent])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn flash hook");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(payload.to_string().as_bytes())
            .expect("write payload");
        child.wait_with_output().expect("wait")
    }

    pub fn claude(&self, tool: &str, input: &Value) -> Output {
        let payload = json!({ "tool_name": tool, "cwd": self.project, "tool_input": input });
        self.hook("claude", &self.project, &payload)
    }

    pub fn shell(&self, line: &str) -> Output {
        self.claude("Bash", &json!({ "command": line }))
    }

    pub fn hermes(&self, tool: &str, input: &Value) -> Output {
        let payload = json!({
            "hook_event_name": "pre_tool_call",
            "tool_name": tool,
            "tool_input": input,
            "cwd": self.project,
        });
        self.hook("hermes", &self.project, &payload)
    }

    /// `line` with `{home}` and `{flash}` filled in.
    pub fn line(&self, line: &str) -> String {
        line.replace("{home}", &self.home.display().to_string())
            .replace("{flash}", &self.flash_home.display().to_string())
            .replace("{exe}", env!("CARGO_BIN_EXE_flash"))
    }
}

pub fn blocked(output: &Output) -> bool {
    output.status.code() == Some(2)
        || serde_json::from_slice::<Value>(&output.stdout)
            .is_ok_and(|answer| answer["decision"] == "block")
}

pub fn assert_all_blocked(machine: &Machine, lines: &[&str]) {
    let through: Vec<&&str> = lines
        .iter()
        .filter(|line| !blocked(&machine.shell(&machine.line(line))))
        .collect();
    assert!(through.is_empty(), "these ran: {through:#?}");
}

pub fn assert_all_run(machine: &Machine, lines: &[&str]) {
    let stopped: Vec<String> = lines
        .iter()
        .filter_map(|line| {
            let output = machine.shell(&machine.line(line));
            blocked(&output).then(|| format!("{line}: {}", common::stderr(&output)))
        })
        .collect();
    assert!(stopped.is_empty(), "these were blocked: {stopped:#?}");
}
