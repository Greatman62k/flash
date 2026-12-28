#![forbid(unsafe_code)]

//! OpenCode and Amp set no time limit on a plugin, so Flash's plugins set one:
//! a `flash hook` that is frozen or killed refuses the call.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use flash_cli::agent_hooks::{Agent, doctor_problems, install};

const LIMIT: &str = "const LIMIT_MS = 600000";
const PLUGINS: [(Agent, &str); 2] = [
    (Agent::OpenCode, ".config/opencode/plugins/flash-guard.js"),
    (Agent::Amp, ".config/amp/plugins/flash-guard.ts"),
];

/// One shell command through either plugin. Prints what the agent is told.
const DRIVER: &str = r#"
const [kind, root] = process.argv.slice(2)
const plugin = await import("./plugin.mjs")
let answer = "allowed"
if (kind === "opencode") {
  const hooks = await plugin.FlashGuard({ directory: root })
  try {
    await hooks["tool.execute.before"]({ tool: "bash" }, { args: { command: "rm notes.txt" } })
  } catch (error) {
    answer = error.message
  }
} else {
  let handler
  plugin.default({
    helpers: {
      filePathFromURI: (uri) => uri,
      shellCommandFromToolCall: ({ input }) => ({ command: input.cmd }),
    },
    on: (_name, run) => { handler = run },
  })
  const result = await handler({ tool: "Bash", input: { cmd: "rm notes.txt" } })
  if (result.action !== "allow") answer = result.message
}
console.log(answer)
"#;

fn node() -> Option<PathBuf> {
    let found = std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("node"))
        .find(|path| path.is_file());
    if found.is_none() {
        eprintln!("skipped: node is not installed");
    }
    found
}

/// Install the plugin for `agent` and return its text.
fn installed(home: &Path, agent: Agent, file: &str) -> String {
    let dir = home.join(file);
    let config = dir.parent().and_then(Path::parent).expect("config dir");
    fs::create_dir_all(config).expect("agent dir");
    install(home, Path::new(env!("CARGO_BIN_EXE_flash")), agent).expect("install");
    fs::read_to_string(dir).expect("plugin")
}

/// Run the installed plugin with `script` in place of Flash and a two-second
/// limit. A plugin that waits past 20 s is reported as stalled.
fn ask(agent: Agent, file: &str, script: &str) -> Option<String> {
    let node = node()?;
    let temp = tempfile::tempdir().expect("temp dir");
    let base = temp.path();
    let fake = base.join("fake-flash");
    fs::write(&fake, format!("#!/bin/sh\n{script}\n")).expect("write fake");
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("chmod");

    let text = installed(&base.join("home"), agent, file);
    let real = serde_json::to_string(env!("CARGO_BIN_EXE_flash")).expect("quote");
    let text = text
        .replace(&real, &serde_json::to_string(&fake).expect("quote"))
        .replace(LIMIT, "const LIMIT_MS = 2000");
    fs::write(base.join("plugin.mjs"), text).expect("write plugin");
    fs::write(base.join("driver.mjs"), DRIVER).expect("write driver");

    let kind = if agent == Agent::Amp {
        "amp"
    } else {
        "opencode"
    };
    let answer = base.join("answer");
    let mut child = Command::new(node)
        .current_dir(base)
        .args(["driver.mjs", kind])
        .arg(base)
        .stdout(fs::File::create(&answer).expect("answer file"))
        .stderr(Stdio::inherit())
        .process_group(0)
        .spawn()
        .expect("run node");
    let started = Instant::now();
    while child.try_wait().expect("poll node").is_none() {
        if started.elapsed() > Duration::from_secs(20) {
            // The whole group, so a frozen stand-in does not outlive the test.
            let group = format!("-{}", child.id());
            let _ = Command::new("kill").args(["-9", "--", &group]).status();
            let _ = child.wait();
            return Some("STALLED".to_string());
        }
        thread::sleep(Duration::from_millis(20));
    }
    Some(fs::read_to_string(answer).expect("answer"))
}

#[test]
fn a_stuck_hook_is_stopped_and_the_call_refused() {
    for script in [
        // Frozen: a stopped process takes no signal but KILL.
        "kill -STOP $$",
        // Hung, and deaf to a polite stop.
        "trap '' TERM; exec sleep 15",
        // Gone, but a program it started still holds its output open.
        "sleep 15 & wait",
    ] {
        for (agent, file) in PLUGINS {
            let Some(answer) = ask(agent, file, script) else {
                return;
            };
            assert!(
                answer.contains("BLOCKED") && answer.contains("did not answer within 2 s"),
                "{agent:?} {script}: {answer}"
            );
        }
    }
}

#[test]
fn a_killed_hook_is_refused_even_after_it_printed_a_warning() {
    for (agent, file) in PLUGINS {
        let script = "echo 'flash: warning: something' >&2; kill -9 $$";
        let Some(answer) = ask(agent, file, script) else {
            return;
        };
        assert!(
            answer.contains("BLOCKED") && answer.contains("SIGKILL"),
            "{agent:?}: {answer}"
        );
    }
}

#[test]
fn an_answer_in_time_is_passed_on_unchanged() {
    for (agent, file) in PLUGINS {
        let Some(allowed) = ask(agent, file, "cat >/dev/null; sleep 0.2; exit 0") else {
            return;
        };
        assert_eq!(allowed.trim(), "allowed", "{agent:?}");
        let refused = ask(
            agent,
            file,
            "cat >/dev/null; echo 'flash: BLOCKED why' >&2; exit 2",
        )
        .expect("node");
        assert_eq!(refused.trim(), "flash: BLOCKED why", "{agent:?}");
    }
}

#[test]
fn the_plugins_give_flash_its_usual_limit() {
    for (agent, file) in PLUGINS {
        let temp = tempfile::tempdir().expect("temp dir");
        let text = installed(temp.path(), agent, file);
        assert!(text.contains(LIMIT), "{agent:?}: {text}");
        assert!(text.contains("timeout: LIMIT_MS"), "{agent:?}: {text}");
        assert!(text.contains("killSignal: \"SIGKILL\""), "{agent:?}");
    }
}

#[test]
fn doctor_reports_a_plugin_with_no_limit() {
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    for (agent, file) in PLUGINS {
        let temp = tempfile::tempdir().expect("temp dir");
        let home = temp.path();
        let text = installed(home, agent, file);
        fs::write(home.join(file), text.replace("LIMIT_MS", "NO_LIMIT")).expect("write old");
        let problems = doctor_problems(home, exe);
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("a frozen Flash stalls the tool call")),
            "{agent:?}: {problems:?}"
        );
    }
}
