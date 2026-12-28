#![forbid(unsafe_code)]

//! Kiro's V2 engine (CLI 2.x, `--v2`, headless runs on 3.x) reads hooks only
//! from the agent in use. `flash doctor` must not call that healthy when the
//! agent has none.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

use agent_hook_util::{run_flash, temp_setup};

struct Kiro {
    temp: tempfile::TempDir,
    home: PathBuf,
    flash_home: PathBuf,
    trust_dir: PathBuf,
}

impl Kiro {
    /// A machine with Kiro, `agents` in `~/.kiro/agents`, after `flash setup`.
    fn set_up(agents: &[&str]) -> Self {
        let kiro = Self::unset(agents);
        kiro.setup();
        kiro
    }

    /// The same machine before `flash setup`.
    fn unset(agents: &[&str]) -> Self {
        let (temp, home, flash_home, trust_dir) = temp_setup();
        let kiro = Self {
            temp,
            home,
            flash_home,
            trust_dir,
        };
        fs::create_dir_all(kiro.home.join(".kiro")).unwrap();
        for name in agents {
            kiro.agent(&kiro.home, name, &json!({"name": name, "tools": ["*"]}));
        }
        kiro
    }

    fn setup(&self) {
        common::assert_success(&run_flash(
            &self.home,
            &self.flash_home,
            &self.trust_dir,
            "n\n",
            &["setup", "--no-service"],
        ));
    }

    fn uninstall(&self) {
        common::assert_success(&run_flash(
            &self.home,
            &self.flash_home,
            &self.trust_dir,
            "y\n",
            &["uninstall"],
        ));
    }

    fn command(&self, program: &str, cwd: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("FLASH_HOME", &self.flash_home)
            .env("FLASH_TRUST_DIR", &self.trust_dir)
            .env("FLASH_TEST_TTY", self.home.join("answer"))
            .env("FLASH_TEST_UI_TTY", "none");
        command
    }

    fn on(&self, project: &Path) {
        let output = self
            .command(env!("CARGO_BIN_EXE_flash"), project)
            .arg("on")
            .output()
            .unwrap();
        // With no daemon here, `on` ends as guard-only rather than 0.
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            common::stderr(&output)
        );
        assert!(said.contains("watcher not active"), "{said}");
    }

    fn sh(&self, script: &str, stdin: &str, cwd: &Path) -> Output {
        let mut child = self
            .command("/bin/sh", cwd)
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A script that runs nothing may exit before the payload is read.
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        child.wait_with_output().unwrap()
    }

    fn snapshots(&self, project: &Path) -> usize {
        let output = self
            .command(env!("CARGO_BIN_EXE_flash"), project)
            .args(["log", "--json"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .matches("\"snapshot_id\"")
            .count()
    }

    fn read(&self, path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn default_agent(&self) -> Option<String> {
        let path = self.home.join(".kiro/settings/cli.json");
        path.exists()
            .then(|| self.read(&path))?
            .get("chat.defaultAgent")?
            .as_str()
            .map(str::to_string)
    }

    fn hook_command(&self, agent: &Path) -> String {
        self.read(agent)["hooks"]["preToolUse"][0]["command"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn assert_gap_free(&self, cwd: &Path) {
        let problems = self.problems(cwd);
        assert!(problems.is_empty(), "{problems:?}");
    }

    fn agent(&self, root: &Path, name: &str, value: &Value) {
        write(
            &root.join(".kiro/agents").join(format!("{name}.json")),
            value,
        );
    }

    fn settings(&self, value: Value) {
        write(&self.home.join(".kiro/settings/cli.json"), &value);
    }

    /// The Kiro problems `flash doctor` prints when run in `cwd`.
    fn problems(&self, cwd: &Path) -> Vec<String> {
        let output = Command::new(env!("CARGO_BIN_EXE_flash"))
            .current_dir(cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("FLASH_HOME", &self.flash_home)
            .env("FLASH_TRUST_DIR", &self.trust_dir)
            .args(["doctor", "--json"])
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", common::stderr(&output)));
        report["problems"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .filter(|problem| problem.contains("Kiro"))
            .map(str::to_string)
            .collect()
    }

    fn assert_healthy(&self) {
        let problems = self.problems(&self.home);
        assert!(problems.is_empty(), "{problems:?}");
    }

    fn assert_gap(&self, cwd: &Path, needle: &str) {
        let problems = self.problems(cwd);
        assert!(
            problems.iter().any(|problem| problem.contains(needle)),
            "want {needle:?} in {problems:?}"
        );
    }

    fn project(&self) -> PathBuf {
        let project = self.temp.path().join("project");
        fs::create_dir_all(project.join("src")).unwrap();
        let init = self
            .command("git", &project)
            .args(["init", "-q"])
            .output()
            .unwrap();
        common::assert_success(&init);
        project
    }
}

fn write(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value.to_string()).unwrap();
}

#[test]
fn a_fresh_setup_makes_a_hooked_agent_the_default() {
    for agents in [&[][..], &["spare"]] {
        let kiro = Kiro::set_up(agents);
        assert_eq!(kiro.default_agent().as_deref(), Some("flash-guard"));
        kiro.assert_healthy();
        // Again, to check that nothing is added twice.
        kiro.setup();
        let agent = kiro.read(&kiro.home.join(".kiro/agents/flash-guard.json"));
        assert_eq!(agent["tools"], json!(["*"]));
        assert_eq!(agent["hooks"]["preToolUse"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn a_chosen_default_agent_and_other_settings_are_kept() {
    let kiro = Kiro::set_up(&[]);
    kiro.settings(json!({"chat.defaultAgent": "theirs", "other": 1}));
    kiro.setup();
    assert_eq!(kiro.default_agent().as_deref(), Some("theirs"));

    kiro.settings(json!({"chat.defaultAgent": "kiro_default", "other": 1}));
    kiro.setup();
    let settings = kiro.read(&kiro.home.join(".kiro/settings/cli.json"));
    assert_eq!(
        settings,
        json!({"chat.defaultAgent": "flash-guard", "other": 1})
    );
}

#[test]
fn a_v3_user_keeps_the_built_in_agent() {
    let kiro = Kiro::unset(&[]);
    kiro.settings(json!({"chat.agentEngine": "v3"}));
    kiro.setup();
    assert_eq!(kiro.default_agent(), None);
    assert!(!kiro.home.join(".kiro/agents/flash-guard.json").exists());
}

#[test]
fn uninstall_takes_back_the_agent_and_the_default() {
    let kiro = Kiro::set_up(&[]);
    kiro.uninstall();
    assert_eq!(kiro.default_agent(), None);
    assert!(!kiro.home.join(".kiro/agents/flash-guard.json").exists());
}

#[test]
fn uninstall_keeps_an_agent_the_user_changed() {
    let kiro = Kiro::set_up(&[]);
    let path = kiro.home.join(".kiro/agents/flash-guard.json");
    let mut agent = kiro.read(&path);
    agent["model"] = json!("mine");
    write(&path, &agent);
    kiro.uninstall();
    assert_eq!(kiro.default_agent().as_deref(), Some("flash-guard"));
    let kept = kiro.read(&path);
    assert_eq!(kept["model"], "mine");
    assert!(kept.get("hooks").is_none(), "{kept}");
}

/// The hook as Kiro's V2 engine would run it, on the payload V2 sends.
#[test]
fn the_written_hooks_save_before_a_v2_write() {
    let kiro = Kiro::set_up(&[]);
    let project = kiro.project();
    kiro.agent(&project, "team", &json!({"name": "team"}));
    kiro.on(&project);

    for agent in [
        kiro.home.join(".kiro/agents/flash-guard.json"),
        project.join(".kiro/agents/team.json"),
    ] {
        let command = kiro.hook_command(&agent);
        let file = project.join("src/notes.txt");
        fs::write(&file, agent.to_string_lossy().as_bytes()).unwrap();
        let before = kiro.snapshots(&project);
        let payload = json!({"hook_event_name": "preToolUse", "cwd": project,
            "tool_name": "write", "tool_input": {"command": "create", "path": file}});
        let output = kiro.sh(&command, &payload.to_string(), &project);
        common::assert_success(&output);
        assert!(
            kiro.snapshots(&project) > before,
            "{}",
            common::stderr(&output)
        );
    }
}

#[test]
fn flash_on_hooks_project_agents_and_uninstall_unhooks_them() {
    let kiro = Kiro::set_up(&[]);
    let project = kiro.project();
    let path = project.join(".kiro/agents/team.json");
    kiro.agent(&project, "team", &json!({"name": "team"}));
    kiro.assert_gap(&project, "run `flash on`");

    kiro.on(&project);
    kiro.assert_gap_free(&project);
    let hooked = fs::read(&path).unwrap();
    kiro.on(&project);
    assert_eq!(fs::read(&path).unwrap(), hooked);

    // A teammate with no Flash at that path gets no error and no block.
    let command = kiro.hook_command(&path);
    let elsewhere = command.replace(env!("CARGO_BIN_EXE_flash"), "/nowhere/flash");
    let output = kiro.sh(&elsewhere, "{}", &project);
    common::assert_success(&output);
    assert!(output.stderr.is_empty(), "{}", common::stderr(&output));

    kiro.uninstall();
    assert_eq!(kiro.read(&path), json!({"name": "team"}));
}

#[test]
fn flash_on_leaves_project_agents_alone_on_v3() {
    let kiro = Kiro::set_up(&[]);
    kiro.settings(json!({"chat.agentEngine": "v3"}));
    let project = kiro.project();
    kiro.agent(&project, "team", &json!({"name": "team"}));
    kiro.on(&project);
    let agent = kiro.read(&project.join(".kiro/agents/team.json"));
    assert_eq!(agent, json!({"name": "team"}));
}

#[test]
fn a_linked_project_agent_is_not_written_through() {
    let kiro = Kiro::set_up(&[]);
    let project = kiro.project();
    let outside = kiro.temp.path().join("outside.json");
    write(&outside, &json!({"name": "outside"}));
    fs::create_dir_all(project.join(".kiro/agents")).unwrap();
    std::os::unix::fs::symlink(&outside, project.join(".kiro/agents/x.json")).unwrap();
    kiro.on(&project);
    assert_eq!(kiro.read(&outside), json!({"name": "outside"}));
}

#[test]
fn a_saved_v3_engine_needs_no_agent_hook() {
    let kiro = Kiro::set_up(&[]);
    kiro.settings(json!({"chat.agentEngine": "v3"}));
    kiro.assert_healthy();

    // Switched back without another `flash setup`: the built-in agent is bare.
    for engine in ["v2", "v1"] {
        kiro.settings(json!({"chat.agentEngine": engine}));
        kiro.assert_gap(&kiro.home, "built-in default agent");
    }
    // Editors connect through `kiro-cli acp`, which has a setting of its own.
    kiro.settings(json!({"chat.agentEngine": "v3", "acp.agentEngine": "v2"}));
    kiro.assert_gap(&kiro.home, "built-in default agent");
}

#[test]
fn making_a_hooked_agent_the_default_closes_the_gap() {
    let kiro = Kiro::set_up(&["mine"]);
    kiro.settings(json!({"chat.defaultAgent": "mine"}));
    kiro.assert_healthy();

    kiro.settings(json!({"chat.defaultAgent": "gone"}));
    kiro.assert_gap(&kiro.home, "`gone`");

    for built_in in ["default", "kiro_default"] {
        kiro.settings(json!({"chat.defaultAgent": built_in}));
        kiro.assert_gap(&kiro.home, "built-in default agent");
    }
}

#[test]
fn an_agent_file_that_replaces_the_built_in_one_counts() {
    let kiro = Kiro::set_up(&["kiro_default"]);
    kiro.assert_healthy();
}

#[test]
fn an_agent_is_found_by_the_name_inside_it() {
    let kiro = Kiro::set_up(&[]);
    kiro.agent(&kiro.home, "file", &json!({"name": "inside"}));
    kiro.setup();
    kiro.settings(json!({"chat.defaultAgent": "inside"}));
    kiro.assert_healthy();
}

/// Kiro 3 rewrites agent files with `hooks` as a list.
#[test]
fn a_rewritten_agent_counts_only_with_flashs_hook() {
    let kiro = Kiro::set_up(&[]);
    let exe = env!("CARGO_BIN_EXE_flash");
    let rewritten = |command: &str| {
        json!({"name": "mine", "hooks": [{"name": "h", "trigger": "PreToolUse", "matcher": "*",
            "action": {"type": "command", "command": command}, "timeout": 600}]})
    };
    kiro.settings(json!({"chat.defaultAgent": "mine"}));
    kiro.agent(
        &kiro.home,
        "mine",
        &rewritten(&format!("'{exe}' hook --agent kiro")),
    );
    kiro.assert_healthy();

    kiro.agent(
        &kiro.home,
        "mine",
        &rewritten("/gone/flash hook --agent kiro"),
    );
    kiro.assert_gap(&kiro.home, "another Flash binary");
    kiro.agent(&kiro.home, "mine", &rewritten("echo other"));
    kiro.assert_gap(&kiro.home, "mine.json");

    // With V3 saved, the V3 hook file serves it.
    kiro.settings(json!({"chat.defaultAgent": "mine", "chat.agentEngine": "v3"}));
    kiro.assert_healthy();
}

#[test]
fn project_agents_and_project_defaults_are_reported_from_inside_the_project() {
    let kiro = Kiro::set_up(&["mine"]);
    kiro.settings(json!({"chat.defaultAgent": "mine"}));
    let project = kiro.project();
    kiro.agent(&project, "team", &json!({"name": "team"}));

    kiro.assert_healthy();
    kiro.assert_gap(&project.join("src"), "team.json");

    fs::remove_dir_all(project.join(".kiro/agents")).unwrap();
    write(
        &project.join(".kiro/settings/cli.json"),
        &json!({"chat.defaultAgent": "kiro_default"}),
    );
    kiro.assert_gap(&project, "built-in default agent");

    // A project agent hides the global one of the same name.
    write(
        &project.join(".kiro/settings/cli.json"),
        &json!({"chat.defaultAgent": "mine"}),
    );
    kiro.agent(&project, "mine", &json!({"name": "mine"}));
    kiro.assert_gap(&project, "mine.json");

    kiro.settings(json!({"chat.defaultAgent": "mine", "chat.agentEngine": "v3"}));
    let problems = kiro.problems(&project);
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn settings_that_cannot_be_read_are_not_called_healthy() {
    let kiro = Kiro::set_up(&["mine"]);
    write(&kiro.home.join(".kiro/settings/cli.json"), &json!({}));
    fs::write(kiro.home.join(".kiro/settings/cli.json"), "{ nope").unwrap();
    kiro.assert_gap(&kiro.home, "cli.json");
}
