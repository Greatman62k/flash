//! Commands a line hands to another shell: a `tmux` or `screen` pane, a shell
//! over SSH, or one inside a container.
//!
//! What runs on this machine, or on folders mounted from it, is saved like any
//! other command. What runs anywhere else cannot be, and that is said.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::parse;

/// How long `docker` is given to answer.
const ASK: Duration = Duration::from_secs(5);
const LARGEST_ANSWER: u64 = 4 * 1024 * 1024;

pub(super) enum Inner {
    /// A shell line this machine runs from `cwd`.
    Line { text: String, cwd: PathBuf },
    /// Typed into a pane: it runs wherever that pane's shell is.
    Keys { text: String },
    /// Folders of this machine a container may write to.
    Mounted { folders: Vec<PathBuf> },
    /// Why something here gets no snapshot.
    Unseen(String),
}

/// What the runs of `line` hand on.
pub(super) fn inner(line: &str, cwd: &Path, user_home: &Path) -> Vec<Inner> {
    let mut out = Vec::new();
    for run in parse::scan(line, cwd).runs {
        match run.program.as_str() {
            "tmux" => tmux(&run.args, &run.cwd, &mut out),
            "screen" => screen(&run.args, &run.cwd, &mut out),
            "ssh" => ssh(line, &run.args, user_home, &mut out),
            "docker" | "podman" | "nerdctl" => {
                containers(&run.program, &run.args, &run.cwd, &mut out)
            }
            "docker-compose" | "podman-compose" => {
                compose(&run.program, &[], &run.args, &run.cwd, &mut out);
            }
            "kubectl" | "oc" if run.args.iter().any(|arg| arg == "exec") => {
                if after_dashes(&run.args).is_none_or(may_change) {
                    out.push(Inner::Unseen(
                        "this line runs a command in a cluster, where Flash saves nothing.".into(),
                    ));
                }
            }
            // Both share the home folder, at the same paths.
            "distrobox" | "toolbox" => {
                if let Some(words) = after_dashes(&run.args) {
                    out.push(Inner::Line {
                        text: quoted(words),
                        cwd: run.cwd.clone(),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// The folders behind a shell that a terminal holds open in a container.
pub(super) fn attached(args: &[String], cwd: &Path) -> Vec<Inner> {
    let mut out = Vec::new();
    let Some((program, rest)) = args.split_first() else {
        return out;
    };
    let program = program.rsplit('/').next().unwrap_or(program);
    // A terminal's client is interactive: take the command to be any. The
    // program is run by name, never by the path another process was given.
    match program {
        // Also how Docker runs its compose plugin: `docker-compose compose`.
        "docker-compose" if rest.first().is_some_and(|arg| arg == "compose") => {
            compose("docker", &["compose"], &rest[1..], cwd, &mut out);
        }
        "docker-compose" => compose(program, &[], rest, cwd, &mut out),
        _ => {
            let mut rest = rest.to_vec();
            if rest.iter().any(|arg| arg == "exec") && !rest.iter().any(|arg| arg == "compose") {
                // Whatever is typed there may change files.
                rest.push("flash-shell".to_string());
            }
            containers(program, &rest, cwd, &mut out);
        }
    }
    out
}

fn after_dashes(args: &[String]) -> Option<&[String]> {
    let at = args.iter().position(|arg| arg == "--")?;
    Some(&args[at + 1..])
}

fn may_change(words: &[String]) -> bool {
    parse::may_change(&quoted(words))
}

/// Words put back together as a shell line. One word alone is already a line.
pub(super) fn quoted(words: &[String]) -> String {
    if let [line] = words {
        return line.clone();
    }
    words
        .iter()
        .map(|word| quote(word))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn quote(word: &str) -> String {
    let plain = |ch: char| ch.is_ascii_alphanumeric() || "_-./=:,+@%~".contains(ch);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// Past the options of `args`, where those in `valued` take the next word
/// unless the value is attached.
fn operands<'a>(args: &'a [String], valued: &str) -> &'a [String] {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if arg == "--" {
            return &args[at + 1..];
        }
        let Some(flags) = arg.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            break;
        };
        let takes = flags
            .char_indices()
            .find(|(_, flag)| valued.contains(*flag))
            .is_some_and(|(i, flag)| i + flag.len_utf8() == flags.len());
        at += if takes { 2 } else { 1 };
    }
    args.get(at..).unwrap_or_default()
}

/// The value of the short option `flag`, attached or not.
fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter().enumerate().find_map(|(at, arg)| {
        let rest = arg.strip_prefix(flag)?;
        if rest.is_empty() {
            args.get(at + 1).map(String::as_str)
        } else {
            Some(rest)
        }
    })
}

fn tmux(args: &[String], cwd: &Path, out: &mut Vec<Inner>) {
    let args = operands(args, "LSfcT");
    // Several tmux commands may be joined with `\;`.
    for command in args.split(|arg| arg == ";") {
        let Some((name, rest)) = command.split_first() else {
            continue;
        };
        let start = value(rest, "-c")
            .and_then(|dir| parse::expand(cwd, dir))
            .unwrap_or_else(|| cwd.to_path_buf());
        match name.as_str() {
            "send-keys" | "send" => {
                let text = typed(operands(rest, "tNc"));
                if !text.trim().is_empty() {
                    out.push(Inner::Keys { text });
                }
            }
            "new-session" | "new" | "new-window" | "neww" | "split-window" | "splitw"
            | "respawn-pane" | "respawnp" | "respawn-window" | "respawnw" => {
                let words = operands(rest, "ceFfntsxyl");
                // With no command, a shell starts there for later lines.
                let text = if words.is_empty() {
                    String::new()
                } else {
                    quoted(words)
                };
                out.push(Inner::Line { text, cwd: start });
            }
            "run-shell" | "run" | "if-shell" | "if" | "display-popup" | "popup" => {
                let start = value(rest, "-d")
                    .and_then(|dir| parse::expand(cwd, dir))
                    .unwrap_or(start);
                for text in operands(rest, "tdcbwhxyeE") {
                    out.push(Inner::Line {
                        text: text.clone(),
                        cwd: start.clone(),
                    });
                }
            }
            _ => {}
        }
    }
}

/// The text `send-keys` types: its words run together, with key names for
/// space and Enter.
fn typed(keys: &[String]) -> String {
    keys.iter()
        .map(|key| match key.as_str() {
            "Enter" | "C-m" | "C-j" | "KPEnter" => "\n",
            "Space" => " ",
            "Tab" => "\t",
            "Escape" | "C-c" | "C-u" | "C-d" | "C-l" | "Up" | "Down" => "",
            other => other,
        })
        .collect()
}

fn screen(args: &[String], cwd: &Path, out: &mut Vec<Inner>) {
    if let Some(at) = args.iter().position(|arg| arg == "-X") {
        if let [command, text, ..] = &args[at + 1..]
            && command == "stuff"
        {
            let text = text
                .replace("\\n", "\n")
                .replace("\\r", "\n")
                .replace("^M", "\n");
            out.push(Inner::Keys { text });
        }
        return;
    }
    let words = operands(args, "STcehps");
    if !words.is_empty() {
        out.push(Inner::Line {
            text: quoted(words),
            cwd: cwd.to_path_buf(),
        });
    }
}

/// The host `ssh` connects to, and the command it runs there.
pub(super) fn destination(args: &[String]) -> Option<(String, &[String])> {
    const VALUED: &str = "BbcDEeFIiJLlmOoPpQRSWw";
    let rest = operands(args, VALUED);
    let (target, rest) = rest.split_first()?;
    let target = target.strip_prefix("ssh://").unwrap_or(target);
    let target = target.rsplit('@').next()?.trim_end_matches('/');
    let host = match target.strip_prefix('[') {
        Some(inside) => inside.split(']').next()?,
        // More than one colon is an IPv6 address, not a port.
        None if target.matches(':').count() == 1 => target.split(':').next()?,
        None => target,
    };
    // Options may follow the host.
    let command = operands(rest, VALUED);
    Some((host.to_string(), command))
}

/// Whether SSH to `host` comes back to this machine, by the plain names for it
/// or through `~/.ssh/config`.
pub(super) fn is_this_machine(host: &str) -> bool {
    let local = |host: &str| {
        let host = host.to_ascii_lowercase();
        let own = ["/proc/sys/kernel/hostname", "/etc/hostname"]
            .iter()
            .find_map(|path| fs::read_to_string(path).ok())
            .or_else(|| answer("hostname", &[], Path::new("/")))
            .map(|name| name.trim().to_ascii_lowercase())
            .unwrap_or_default();
        matches!(
            host.as_str(),
            "localhost" | "::1" | "0.0.0.0" | "ip6-localhost"
        ) || host.starts_with("127.")
            || (!own.is_empty()
                && (host == own
                    || host.strip_suffix(".local") == Some(own.as_str())
                    || own.strip_suffix(".local") == Some(host.as_str())))
    };
    local(host) || configured(host).is_some_and(|name| local(&name))
}

/// The `HostName` that `~/.ssh/config` gives `host`.
fn configured(host: &str) -> Option<String> {
    let home = crate::project::home_dir().ok()?;
    let text = fs::read_to_string(home.join(".ssh/config")).ok()?;
    let mut ours = false;
    for line in text.lines() {
        let mut words = line.split(|ch: char| ch.is_whitespace() || ch == '=');
        let key = words.find(|word| !word.is_empty()).unwrap_or_default();
        let mut values = words.filter(|word| !word.is_empty());
        if key.eq_ignore_ascii_case("host") {
            ours = values.any(|value| value == host);
        } else if ours && key.eq_ignore_ascii_case("hostname") {
            return values.next().map(ToOwned::to_owned);
        }
    }
    None
}

fn ssh(line: &str, args: &[String], user_home: &Path, out: &mut Vec<Inner>) {
    let Some((host, command)) = destination(args) else {
        return;
    };
    let text = command.join(" ");
    if is_this_machine(&host) {
        // With no command, what it runs is piped in from the line.
        out.push(Inner::Line {
            text: if command.is_empty() {
                line.to_string()
            } else {
                text
            },
            cwd: user_home.to_path_buf(),
        });
    } else if command.is_empty() || parse::may_change(&text) {
        out.push(Inner::Unseen(format!(
            "this line runs on {host} over SSH, where Flash saves nothing."
        )));
    }
}

fn containers(program: &str, args: &[String], cwd: &Path, out: &mut Vec<Inner>) {
    let mut at = 0;
    // Options before the subcommand.
    while let Some(arg) = args.get(at).filter(|arg| arg.starts_with('-')) {
        let valued = matches!(
            arg.as_str(),
            "-H" | "--host" | "-c" | "--context" | "--config" | "-l" | "--log-level"
        );
        at += if valued { 2 } else { 1 };
    }
    let Some((mut name, mut rest)) = args[at.min(args.len())..].split_first() else {
        return;
    };
    if name == "container"
        && let Some((next, more)) = rest.split_first()
    {
        (name, rest) = (next, more);
    }
    match name.as_str() {
        "compose" => compose(program, &["compose"], rest, cwd, out),
        "run" | "create" => mounted_on_the_line(rest, cwd, out),
        "exec" => {
            let mut words = rest;
            while let Some(arg) = words.first().filter(|arg| arg.starts_with('-')) {
                let valued = matches!(
                    arg.as_str(),
                    "-e" | "--env"
                        | "--env-file"
                        | "-u"
                        | "--user"
                        | "-w"
                        | "--workdir"
                        | "--detach-keys"
                );
                words = words.get(if valued { 2 } else { 1 }..).unwrap_or_default();
            }
            let Some((container, command)) = words.split_first() else {
                return;
            };
            if !command.is_empty() && may_change(command) {
                mounts_of(program, container, cwd, out);
            }
        }
        _ => {}
    }
}

/// `-v SOURCE:TARGET` and `--mount type=bind,source=...`.
fn mounted_on_the_line(args: &[String], cwd: &Path, out: &mut Vec<Inner>) {
    let mut folders = Vec::new();
    for (at, arg) in args.iter().enumerate() {
        let given = |short: &str, long: &str| {
            if arg == short || arg == long {
                args.get(at + 1).map(String::as_str)
            } else {
                arg.strip_prefix(long)
                    .and_then(|rest| rest.strip_prefix('='))
            }
        };
        let source = if let Some(spec) = given("-v", "--volume") {
            let mut parts = spec.split(':');
            let source = parts.next().unwrap_or_default();
            let target = parts.next();
            let fixed = parts
                .next()
                .is_some_and(|how| how.split(',').any(|h| h == "ro"));
            // A name with no `/` is a volume the engine keeps.
            let path = source.starts_with(['/', '.', '~', '$']) || source == "_";
            (target.is_some() && path && !fixed).then_some(source)
        } else if let Some(spec) = given("--mount", "--mount") {
            let fields: Vec<&str> = spec.split(',').collect();
            let fixed = fields
                .iter()
                .any(|field| matches!(*field, "ro" | "readonly" | "ro=true" | "readonly=true"));
            fields
                .iter()
                .find_map(|field| {
                    field
                        .strip_prefix("source=")
                        .or_else(|| field.strip_prefix("src="))
                })
                .filter(|_| fields.contains(&"type=bind") && !fixed)
        } else {
            None
        };
        let Some(source) = source else { continue };
        // `$(pwd)` reads as `_`, and is the folder the line runs in.
        let source = if source == "_" { "." } else { source };
        match parse::expand(cwd, source) {
            Some(path) if path.exists() => folders.push(path),
            _ if source.contains('$') => out.push(Inner::Unseen(format!(
                "Flash could not work out the mounted folder `{source}`, so it may have no snapshot."
            ))),
            _ => {}
        }
    }
    if !folders.is_empty() {
        out.push(Inner::Mounted { folders });
    }
}

/// Ask the engine which folders of this machine `container` can write to.
pub(super) fn mounts_of(program: &str, container: &str, cwd: &Path, out: &mut Vec<Inner>) {
    let format =
        "{{range .Mounts}}{{if and (eq .Type \"bind\") .RW}}{{println .Source}}{{end}}{{end}}";
    match answer(program, &["inspect", "--format", format, "--", container], cwd) {
        Some(list) => {
            let folders: Vec<PathBuf> = list
                .lines()
                .map(PathBuf::from)
                .filter(|path| path.is_absolute() && path.exists())
                .collect();
            if !folders.is_empty() {
                out.push(Inner::Mounted { folders });
            }
        }
        None => out.push(Inner::Unseen(format!(
            "Flash could not ask {program} which folders `{container}` can write to, so changes there may have no snapshot."
        ))),
    }
}

/// `compose exec` and `run`: the folders the compose file mounts.
fn compose(program: &str, before: &[&str], args: &[String], cwd: &Path, out: &mut Vec<Inner>) {
    let Some(at) = args.iter().position(|arg| arg == "exec" || arg == "run") else {
        return;
    };
    if args[at] == "run" {
        mounted_on_the_line(&args[at + 1..], cwd, out);
    }
    let mut ask: Vec<&str> = before.to_vec();
    ask.extend(args[..at].iter().map(String::as_str));
    ask.extend(["config", "--format", "json"]);
    let Some(config) = answer(program, &ask, cwd)
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
    else {
        out.push(Inner::Unseen(format!(
            "Flash could not ask {program} which folders the services mount, so changes there may have no snapshot."
        )));
        return;
    };
    let folders: Vec<PathBuf> = config["services"]
        .as_object()
        .into_iter()
        .flat_map(|services| services.values())
        // Only the service named on the line.
        .zip(
            config["services"]
                .as_object()
                .into_iter()
                .flat_map(|s| s.keys()),
        )
        .filter(|(_, name)| args[at + 1..].contains(name))
        .flat_map(|(service, _)| service["volumes"].as_array().into_iter().flatten())
        .filter(|volume| volume["type"] == "bind" && volume["read_only"] != true)
        .filter_map(|volume| volume["source"].as_str().map(PathBuf::from))
        .filter(|path| path.exists())
        .collect();
    if !folders.is_empty() {
        out.push(Inner::Mounted { folders });
    }
}

/// What `program` prints, if it succeeds in time.
fn answer(program: &str, args: &[&str], cwd: &Path) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let out = child.stdout.take()?;
    // Read while it runs: a full pipe would stop it.
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        out.take(LARGEST_ANSWER).read_to_string(&mut text).ok()?;
        Some(text)
    });
    let started = Instant::now();
    loop {
        match child.try_wait().ok()? {
            Some(status) if status.success() => return reader.join().ok()?,
            Some(_) => return None,
            None if started.elapsed() > ASK => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
