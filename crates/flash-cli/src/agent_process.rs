//! Which process is the agent, so that nothing it starts counts as a person.
//!
//! An agent runs its own hook, so the first process above the hook that is not
//! a wrapper such as `sh -c` is the agent. A command that weakens protection is
//! refused when a recorded agent is above it, however the command was built.
//! A process that detaches from its parents is still known by the mark the
//! agent passed on to it (`agent_mark`). Nothing here stops a file being
//! written, so this is friction and not a lock.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::{Context, Result};

use crate::agent_mark;

/// In the Flash home: one `pid<TAB>start time` line for each agent seen.
const FILE: &str = "agents";
const DEPTH: usize = 32;
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ash", "ksh", "fish"];
const WRAPPERS: &[&str] = &["env", "timeout", "nice", "nohup", "stdbuf", "setsid"];
/// Processes a person's own terminals also hang from.
const SHARED: &[&str] = &[
    "init", "systemd", "launchd", "tmux", "screen", "sshd", "login", "su", "sudo", "runuser",
];

#[derive(Debug)]
struct Process {
    pid: u32,
    parent: u32,
    /// Tells this process from a later one given the same number.
    started: String,
    args: Vec<String>,
}

impl Process {
    fn name(&self) -> &str {
        let program = self.args.first().map_or("", String::as_str);
        let base = program.rsplit('/').next().unwrap_or(program);
        base.trim_start_matches('-').trim_end_matches(':')
    }

    /// A shell running one line, not one a person types into.
    fn runs_one_line(&self) -> bool {
        SHELLS.contains(&self.name())
            && self
                .args
                .iter()
                .skip(1)
                .take_while(|arg| arg.starts_with('-'))
                .any(|arg| !arg.starts_with("--") && arg.contains('c'))
    }

    fn record(&self) -> String {
        format!("{}\t{}", self.pid, self.started)
    }
}

/// Record the agent that is running this hook.
pub(crate) fn remember(home: &Path) -> Result<()> {
    let chain = above_this_process();
    let own = std::env::current_exe().ok();
    let own = own.as_deref().and_then(Path::file_name);
    let Some(agent) = agent_among(&chain, own.and_then(|name| name.to_str())) else {
        return Ok(());
    };
    if !home.is_dir() {
        return Ok(());
    }
    // On every call: an agent recorded by an earlier Flash has no mark yet.
    agent_mark::put(agent.pid);
    let mut seen: Vec<String> = recorded(home).into_iter().filter(|l| alive(l)).collect();
    if seen.contains(&agent.record()) {
        return Ok(());
    }
    seen.push(agent.record());
    let temp = home.join(format!("{FILE}.{}", std::process::id()));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .and_then(|mut file| file.write_all(format!("{}\n", seen.join("\n")).as_bytes()))
        .and_then(|()| fs::rename(&temp, home.join(FILE)))
        .with_context(|| format!("record the agent in {}", home.display()))
}

/// Whether a recorded agent started this process, directly or not.
pub(crate) fn started_by_agent(home: &Path) -> bool {
    let seen = recorded(home);
    !seen.is_empty()
        && above_this_process()
            .iter()
            .any(|process| seen.contains(&process.record()))
}

fn recorded(home: &Path) -> Vec<String> {
    let text = fs::read_to_string(home.join(FILE)).unwrap_or_default();
    text.lines().map(str::to_string).collect()
}

fn alive(line: &str) -> bool {
    let pid = line.split('\t').next().and_then(|pid| pid.parse().ok());
    pid.and_then(read)
        .is_some_and(|found| found.record() == line)
}

/// The parent, its parent, and so on, nearest first.
fn above_this_process() -> Vec<Process> {
    let mut chain = Vec::new();
    let mut pid = std::os::unix::process::parent_id();
    while pid > 1 && chain.len() < DEPTH {
        let Some(process) = read(pid) else { break };
        pid = process.parent;
        chain.push(process);
    }
    chain
}

/// `None` when a person's own shell or terminal comes first: the hook was run
/// by hand, and recording anything above would refuse that person.
fn agent_among<'a>(chain: &'a [Process], own: Option<&str>) -> Option<&'a Process> {
    let first = chain.iter().find(|process| {
        let name = process.name();
        !(process.runs_one_line() || WRAPPERS.contains(&name) || Some(name) == own)
    })?;
    let name = first.name();
    (!SHELLS.contains(&name) && !SHARED.contains(&name)).then_some(first)
}

#[cfg(target_os = "linux")]
fn read(pid: u32) -> Option<Process> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let cmdline = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args = cmdline
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    from_stat(pid, &stat, args)
}

/// The program name in `stat` may hold spaces and brackets, so count fields
/// from the last `)`.
#[cfg(target_os = "linux")]
fn from_stat(pid: u32, stat: &str, args: Vec<String>) -> Option<Process> {
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some(Process {
        pid,
        parent: fields.get(1)?.parse().ok()?,
        started: (*fields.get(19)?).to_string(),
        args,
    })
}

#[cfg(not(target_os = "linux"))]
fn read(pid: u32) -> Option<Process> {
    let output = std::process::Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .args(["-ww", "-o", "ppid=,lstart=,command=", "-p"])
        .arg(pid.to_string())
        .output()
        .ok()?;
    from_ps(pid, &String::from_utf8_lossy(&output.stdout))
}

/// `ps` prints the parent, five words of start time, then the command line.
#[cfg(any(test, not(target_os = "linux")))]
fn from_ps(pid: u32, line: &str) -> Option<Process> {
    let mut words = line.split_whitespace();
    let parent = words.next()?.parse().ok()?;
    let started: Vec<&str> = words.by_ref().take(5).collect();
    let args: Vec<String> = words.map(str::to_string).collect();
    (started.len() == 5 && !args.is_empty()).then(|| Process {
        pid,
        parent,
        started: started.join(" "),
        args,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(lines: &[&str]) -> Vec<Process> {
        let process = |(index, line): (usize, &&str)| Process {
            pid: 100 + index as u32,
            parent: 101 + index as u32,
            started: "1".to_string(),
            args: line.split(' ').map(str::to_string).collect(),
        };
        lines.iter().enumerate().map(process).collect()
    }

    fn agent(lines: &[&str]) -> Option<String> {
        agent_among(&chain(lines), Some("flash")).map(|found| found.name().to_string())
    }

    #[test]
    fn wrappers_around_the_hook_are_stepped_over() {
        let found = agent(&[
            "/x/flash hook",
            "/bin/sh -c flash",
            "timeout 5",
            "node cli.js",
        ]);
        assert_eq!(found.as_deref(), Some("node"));
        assert_eq!(
            agent(&["bash -lc x", "claude", "-zsh"]).as_deref(),
            Some("claude")
        );
    }

    #[test]
    fn a_hook_run_by_hand_records_nothing() {
        assert_eq!(agent(&["-zsh", "login"]), None);
        assert_eq!(agent(&["bash", "gnome-terminal-server"]), None);
        assert_eq!(agent(&["sh -c x", "tmux: server"]), None);
        assert_eq!(agent(&["sshd: me@pts/0"]), None);
    }

    #[test]
    fn a_ps_line_is_read() {
        let found = from_ps(7, "  3 Tue Dec 29 07:13:00 2026 /bin/zsh -c ls\n").expect("line");
        assert_eq!((found.parent, found.name()), (3, "zsh"));
        assert_eq!(found.started, "Tue Dec 29 07:13:00 2026");
        assert!(found.runs_one_line());
        assert!(from_ps(7, "").is_none());
    }
}
