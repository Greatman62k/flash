//! Where the shells behind VS Code's terminals are right now.
//!
//! The hook payload names the session's folder, not the shell's, and a `cd` the
//! person typed is in no payload. The system knows: each shell's folder is read
//! from the running process. That covers a shell in a VS Code terminal, and one
//! reached from such a terminal through `tmux`, `screen`, SSH to this machine,
//! or a container whose folders are mounted from it.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::remote;

const SHELLS: &[&str] = &[
    "bash", "zsh", "fish", "sh", "dash", "ash", "ksh", "mksh", "tcsh", "csh", "nu", "pwsh",
    "xonsh", "elvish",
];

/// What the command line of VS Code's own processes holds, on a desktop or a
/// remote server.
const VSCODE: &[&str] = &[
    "Visual Studio Code",
    "Code Helper",
    "Code - Insiders",
    ".vscode-server",
    "/snap/code/",
    "VSCodium",
];

/// The program names of VS Code's processes on Linux.
const PROGRAMS: &[&str] = &["code", "code-insiders", "code-oss", "codium"];

/// How far up a process's parents are followed, in case the list changed while
/// it was read.
const HIGHEST: usize = 32;

struct Process {
    pid: u32,
    parent: u32,
    /// The program's name, without a path or a login shell's `-`.
    name: String,
    args: Vec<String>,
    /// It is this user's, with the same home folder.
    ours: bool,
    /// It has a terminal, as a shell someone types into does.
    tty: bool,
    /// Its environment says it was started in a VS Code terminal.
    marked: bool,
}

/// What the terminals lead to.
#[derive(Default)]
pub(crate) struct Live {
    /// The folder of every shell found.
    pub(crate) folders: Vec<PathBuf>,
    /// Other machines a terminal is connected to over SSH.
    pub(crate) remote: Vec<String>,
    /// The `docker exec` and `run` commands open in a terminal.
    pub(crate) containers: Vec<Vec<String>>,
}

/// The process ids to ask for their folder, and where else terminals lead.
#[derive(Default)]
struct Picked {
    shells: Vec<u32>,
    remote: Vec<String>,
    containers: Vec<Vec<String>>,
}

/// Every shell of a VS Code terminal of this user, and those behind them.
pub(super) fn vscode(user_home: &Path) -> Result<Live, String> {
    let table = processes(user_home)?;
    live(pick_vscode(&table, &remote::is_this_machine))
}

/// The shells inside `tmux` and `screen`, whoever started them.
pub(super) fn multiplexed(user_home: &Path) -> Result<Vec<PathBuf>, String> {
    let table = processes(user_home)?;
    let picked = Picked {
        shells: behind(&table, is_multiplexer, false),
        ..Picked::default()
    };
    Ok(live(picked)?.folders)
}

fn live(picked: Picked) -> Result<Live, String> {
    Ok(Live {
        folders: folders(&picked.shells)?,
        remote: picked.remote,
        containers: picked.containers,
    })
}

fn proc_is_here() -> bool {
    Path::new("/proc/self/environ").exists()
}

fn processes(user_home: &Path) -> Result<Vec<Process>, String> {
    if proc_is_here() {
        from_proc(user_home)
    } else {
        // macOS hides the environment of system shells, so only the parents
        // tell which shell is VS Code's.
        let list = run(
            &["/bin/ps", "/usr/bin/ps"],
            &["-axww", "-o", "pid=,ppid=,command="],
        )?;
        Ok(from_ps(&String::from_utf8_lossy(&list)))
    }
}

/// Linux. A process of another user, or with another home folder, keeps its
/// place in the chain of parents but is never picked.
fn from_proc(user_home: &Path) -> Result<Vec<Process>, String> {
    let entries = fs::read_dir("/proc").map_err(|error| format!("read /proc: {error}"))?;
    let home = real(user_home);
    let mut table = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        let path = entry.path();
        // `pid (name) state parent group session terminal ...`
        let Ok(stat) = fs::read_to_string(path.join("stat")) else {
            continue;
        };
        let Some((head, tail)) = stat.rsplit_once(')') else {
            continue;
        };
        let comm = head.split_once('(').map_or("", |pair| pair.1).to_string();
        let fields: Vec<&str> = tail.split_whitespace().collect();
        let Some(parent) = fields.get(1).and_then(|field| field.parse().ok()) else {
            continue;
        };
        let has_terminal = fields.get(4).is_some_and(|field| *field != "0");
        let args: Vec<String> = fs::read(path.join("cmdline"))
            .unwrap_or_default()
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| String::from_utf8_lossy(arg).into_owned())
            .collect();
        // Another user's processes cannot be read, and are not ours to follow.
        let environ = fs::read(path.join("environ")).ok();
        let mut same_home = false;
        let mut term_program = false;
        let mut injected = false;
        for var in environ
            .iter()
            .flat_map(|vars| vars.split(|byte| *byte == 0))
        {
            if let Some(value) = var.strip_prefix(b"HOME=") {
                same_home = real(Path::new(std::ffi::OsStr::from_bytes(value))) == home;
            }
            term_program |= var == b"TERM_PROGRAM=vscode";
            injected |=
                var.starts_with(b"VSCODE_INJECTION=") || var.starts_with(b"VSCODE_IPC_HOOK_CLI=");
        }
        let program = fs::read_link(path.join("exe"))
            .ok()
            .and_then(|exe| exe.file_name()?.to_str().map(ToOwned::to_owned))
            .unwrap_or_default();
        let vscode_itself = PROGRAMS.contains(&program.as_str());
        table.push(Process {
            pid,
            parent,
            name: if vscode_itself { program } else { comm },
            args,
            ours: same_home,
            // A process whose home is elsewhere is left alone.
            tty: same_home && has_terminal,
            marked: same_home && (term_program || (has_terminal && injected)),
        });
    }
    Ok(table)
}

/// The output of `ps -o pid=,ppid=,command=`. Every process counts as having
/// a terminal there, as only its parents say whose it is.
fn from_ps(list: &str) -> Vec<Process> {
    list.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid = words.next()?.parse().ok()?;
            let parent = words.next()?.parse().ok()?;
            let args: Vec<String> = words.map(ToOwned::to_owned).collect();
            let program = args.first()?;
            let name = program.rsplit('/').next().unwrap_or(program);
            Some(Process {
                pid,
                parent,
                name: name.trim_start_matches('-').to_string(),
                ours: true,
                tty: true,
                args,
                marked: false,
            })
        })
        .collect()
}

fn is_vscode(process: &Process) -> bool {
    let command = process.args.join(" ");
    PROGRAMS.contains(&process.name.as_str()) || VSCODE.iter().any(|mark| command.contains(mark))
}

fn is_multiplexer(process: &Process) -> bool {
    // `tmux: server`, and `screen` which names its server `SCREEN`.
    let name = process.name.to_ascii_lowercase();
    name.starts_with("tmux") || name == "screen"
}

fn is_sshd(process: &Process) -> bool {
    process.name.starts_with("sshd")
}

/// Whether some parent of `process` is one that `wanted` picks.
fn under(by_pid: &HashMap<u32, &Process>, process: &Process, wanted: fn(&Process) -> bool) -> bool {
    let mut parent = process.parent;
    for _ in 0..HIGHEST {
        let Some(found) = by_pid.get(&parent) else {
            return false;
        };
        if wanted(found) {
            return true;
        }
        parent = found.parent;
    }
    false
}

fn by_pid(table: &[Process]) -> HashMap<u32, &Process> {
    table.iter().map(|process| (process.pid, process)).collect()
}

fn is_shell(process: &Process) -> bool {
    SHELLS.contains(&process.name.as_str())
}

/// The shells with a parent that `wanted` picks. `typed`: only those with a
/// terminal.
fn behind(table: &[Process], wanted: fn(&Process) -> bool, typed: bool) -> Vec<u32> {
    let by_pid = by_pid(table);
    table
        .iter()
        .filter(|process| process.ours && is_shell(process) && (process.tty || !typed))
        .filter(|process| under(&by_pid, process, wanted))
        .map(|process| process.pid)
        .collect()
}

/// A shell is VS Code's if its environment says so, or if it has a terminal and
/// VS Code is among its parents: a shell start-up file, `tmux` and others
/// replace `TERM_PROGRAM`.
fn pick_vscode(table: &[Process], is_here: &dyn Fn(&str) -> bool) -> Picked {
    let by_pid = by_pid(table);
    let mut picked = Picked::default();
    let (mut multiplexer, mut local_ssh) = (false, false);
    for process in table {
        let inside = process.marked || (process.tty && under(&by_pid, process, is_vscode));
        if !inside {
            continue;
        }
        if is_shell(process) {
            picked.shells.push(process.pid);
        }
        // The server of a multiplexer is no one's client.
        multiplexer |= is_multiplexer(process) && !process.name.ends_with("server");
        match process.name.split(':').next().unwrap_or_default() {
            "ssh" if !carries_no_shell(&process.args) => {
                match remote::destination(&process.args[1..]) {
                    Some((host, _)) if is_here(&host) => local_ssh = true,
                    Some((host, _)) if process.tty && !picked.remote.contains(&host) => {
                        picked.remote.push(host);
                    }
                    _ => {}
                }
            }
            "docker" | "podman" | "nerdctl" | "docker-compose"
                if process.args.iter().any(|arg| arg == "exec" || arg == "run") =>
            {
                picked.containers.push(process.args.clone());
            }
            _ => {}
        }
    }
    let mut more = Vec::new();
    if multiplexer {
        more.extend(behind(table, is_multiplexer, false));
    }
    if local_ssh {
        more.extend(behind(table, is_sshd, true));
    }
    for pid in more {
        if !picked.shells.contains(&pid) {
            picked.shells.push(pid);
        }
    }
    picked
}

/// SSH for a tunnel, or under Git, opens no shell to type into.
fn carries_no_shell(args: &[String]) -> bool {
    args.iter()
        .any(|arg| matches!(arg.as_str(), "-N" | "-W") || arg.contains("git-"))
}

/// The folder each of `pids` is in.
fn folders(pids: &[u32]) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    if pids.is_empty() {
        return Ok(found);
    }
    if proc_is_here() {
        for pid in pids {
            // It may have just ended, or be another user's.
            if let Ok(folder) = fs::read_link(format!("/proc/{pid}/cwd")) {
                add(&mut found, folder);
            }
        }
    } else {
        let pids: Vec<String> = pids.iter().map(u32::to_string).collect();
        let open = run(
            &["/usr/sbin/lsof", "/usr/bin/lsof"],
            &[
                "-a",
                "-d",
                "cwd",
                "-Fpn",
                "-w",
                "-n",
                "-P",
                "-p",
                &pids.join(","),
            ],
        )?;
        for folder in cwd_lines(&open) {
            add(&mut found, folder);
        }
    }
    Ok(found)
}

fn run(places: &[&str], args: &[&str]) -> Result<Vec<u8>, String> {
    let program = places
        .iter()
        .find(|place| Path::new(place).exists())
        .ok_or_else(|| format!("{} is missing", places[0]))?;
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("run {program}: {error}"))?;
    // `lsof` also fails when one of the processes has just ended.
    if output.stdout.is_empty() && !output.status.success() {
        return Err(format!("{program} failed"));
    }
    Ok(output.stdout)
}

/// The paths in `lsof -Fn` output.
fn cwd_lines(output: &[u8]) -> impl Iterator<Item = PathBuf> + '_ {
    output
        .split(|byte| *byte == b'\n')
        .filter_map(|line| line.strip_prefix(b"n"))
        .map(|path| PathBuf::from(OsString::from_vec(path.to_vec())))
}

fn add(folders: &mut Vec<PathBuf>, folder: PathBuf) {
    // A deleted folder reads as a name that is not there.
    if folder.is_dir() && !folders.contains(&folder) {
        folders.push(folder);
    }
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
#[path = "live_shells_tests.rs"]
mod tests;
