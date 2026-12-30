//! Shell wrapper stripping for agent hooks.

use std::path::{Path, PathBuf};

pub(super) enum Unwrapped {
    Exec {
        name: String,
        args: Vec<String>,
        cwd: PathBuf,
    },
    Shell {
        command: String,
        cwd: PathBuf,
    },
    Eval {
        command: String,
    },
}

pub(super) fn unwrap_wrappers(words: &[String], cwd: &Path) -> Option<Unwrapped> {
    let mut index = 0;
    let mut current_cwd = cwd.to_path_buf();
    loop {
        while index < words.len() && is_assignment(&words[index]) {
            index += 1;
        }
        let word = words.get(index)?;
        let base = basename(word);
        match base {
            "env" => {
                index = skip_env(words, index + 1, &mut current_cwd);
            }
            "sudo" => {
                index = skip_sudo(words, index + 1, &mut current_cwd);
            }
            "command" => {
                index += 1;
                if words
                    .get(index)
                    .is_some_and(|word| word == "-v" || word == "-V")
                {
                    return None;
                }
                while words
                    .get(index)
                    .is_some_and(|word| word.starts_with('-') && word != "--")
                {
                    index += 1;
                }
                if words.get(index).is_some_and(|word| word == "--") {
                    index += 1;
                }
            }
            "exec" => {
                index += 1;
                while words
                    .get(index)
                    .is_some_and(|word| word.starts_with('-') && word != "--")
                {
                    if words.get(index).is_some_and(|word| word == "-a") {
                        index += 1;
                    }
                    index += 1;
                }
                if words.get(index).is_some_and(|word| word == "--") {
                    index += 1;
                }
            }
            "nice" => {
                index = skip_option_values(words, index + 1, &["-n"]);
            }
            "ionice" => {
                index = skip_option_values(words, index + 1, &["-c", "-n", "-p"]);
            }
            "stdbuf" => {
                index = skip_option_values(words, index + 1, &["-i", "-o", "-e"]);
            }
            "timeout" => {
                index += 1;
                while words.get(index).is_some_and(|word| word.starts_with('-')) {
                    if words.get(index).is_some_and(|word| {
                        matches!(word.as_str(), "-s" | "-k" | "--signal" | "--kill-after")
                    }) {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            "xargs" => {
                index += 1;
                while let Some(word) = words.get(index) {
                    if word == "--" {
                        index += 1;
                        break;
                    }
                    if matches!(
                        word.as_str(),
                        "-I" | "-n" | "-L" | "-P" | "-d" | "-E" | "-s" | "-a"
                    ) {
                        index += 2;
                        continue;
                    }
                    if word.starts_with('-') {
                        index += 1;
                        continue;
                    }
                    break;
                }
            }
            "nohup" | "setsid" | "builtin" | "noglob" | "nocorrect" | "unbuffer" | "busybox" => {
                index += 1;
                while words
                    .get(index)
                    .is_some_and(|word| word.starts_with('-') && word != "--")
                {
                    index += 1;
                }
                if words.get(index).is_some_and(|word| word == "--") {
                    index += 1;
                }
            }
            "time" => {
                index += 1;
                while words.get(index).is_some_and(|word| word == "-p") {
                    index += 1;
                }
            }
            "!" | "if" | "then" | "else" | "elif" | "fi" | "for" | "while" | "until" | "do"
            | "done" | "case" | "esac" | "in" | "function" | "select" | "{" | "}" => {
                index += 1;
            }
            "bash" | "sh" | "zsh" | "dash" | "ksh" | "mksh" | "ash" => {
                return shell_c_command(&words[index + 1..]).map(|command| Unwrapped::Shell {
                    command,
                    cwd: current_cwd,
                });
            }
            // `script` runs a command in a terminal of its own.
            "script" => {
                return script_command(&words[index + 1..]).map(|command| Unwrapped::Shell {
                    command,
                    cwd: current_cwd,
                });
            }
            // `flash run sh -c ...` hides its line like any other wrapper. A
            // program it runs directly stays a `flash` call.
            "flash" if words.get(index + 1).is_some_and(|word| word == "run") => {
                return Some(
                    flash_run_shell(&words[index + 2..], &current_cwd).unwrap_or_else(|| {
                        Unwrapped::Exec {
                            name: word.clone(),
                            args: words[index + 1..].to_vec(),
                            cwd: current_cwd,
                        }
                    }),
                );
            }
            "eval" => {
                let mut rest = &words[index + 1..];
                if rest.first().is_some_and(|word| word == "--") {
                    rest = &rest[1..];
                }
                let command = rest.join(" ");
                if command.trim().is_empty() {
                    return None;
                }
                return Some(Unwrapped::Eval { command });
            }
            _ => {
                return Some(Unwrapped::Exec {
                    name: word.clone(),
                    args: words[index + 1..].to_vec(),
                    cwd: current_cwd,
                });
            }
        }
    }
}

/// The line `flash run` hands to a shell or `eval`, if it does.
fn flash_run_shell(args: &[String], cwd: &Path) -> Option<Unwrapped> {
    let args = args.strip_prefix(&["--".to_string()]).unwrap_or(args);
    unwrap_wrappers(args, cwd)
        .filter(|inner| matches!(inner, Unwrapped::Shell { .. } | Unwrapped::Eval { .. }))
}

fn skip_env(words: &[String], mut index: usize, cwd: &mut PathBuf) -> usize {
    while let Some(word) = words.get(index) {
        if word == "--" {
            return index + 1;
        }
        if matches!(
            word.as_str(),
            "-i" | "--ignore-environment" | "-0" | "-v" | "--debug"
        ) {
            index += 1;
            continue;
        }
        if matches!(word.as_str(), "-u" | "--unset") {
            index += 2;
            continue;
        }
        if word.starts_with("--unset=") {
            index += 1;
            continue;
        }
        if matches!(word.as_str(), "-C" | "--chdir") {
            if let Some(dir) = words.get(index + 1).and_then(|dir| resolve_dir(cwd, dir)) {
                *cwd = dir;
            }
            index += 2;
            continue;
        }
        if let Some(dir) = word.strip_prefix("--chdir=") {
            if let Some(path) = resolve_dir(cwd, dir) {
                *cwd = path;
            }
            index += 1;
            continue;
        }
        if matches!(word.as_str(), "-S" | "--split-string") {
            index += 2;
            continue;
        }
        if word.starts_with("--split-string=") {
            index += 1;
            continue;
        }
        if is_assignment(word) {
            index += 1;
            continue;
        }
        break;
    }
    index
}

fn skip_sudo(words: &[String], mut index: usize, cwd: &mut PathBuf) -> usize {
    while let Some(word) = words.get(index) {
        if word == "--" {
            return index + 1;
        }
        if matches!(
            word.as_str(),
            "-u" | "-g" | "-p" | "-h" | "-r" | "-t" | "-T" | "-D" | "-R" | "-U" | "-a" | "-C"
        ) {
            if word == "-D"
                && let Some(dir) = words.get(index + 1).and_then(|dir| resolve_dir(cwd, dir))
            {
                *cwd = dir;
            }
            index += 2;
            continue;
        }
        if word.starts_with('-') && word.len() > 1 {
            index += 1;
            continue;
        }
        if is_assignment(word) {
            index += 1;
            continue;
        }
        break;
    }
    index
}

fn skip_option_values(words: &[String], mut index: usize, options: &[&str]) -> usize {
    while let Some(word) = words.get(index) {
        if options.contains(&word.as_str()) {
            index += 2;
            continue;
        }
        if word.starts_with('-') {
            index += 1;
            continue;
        }
        break;
    }
    index
}

/// `script -c COMMAND FILE`, or the BSD form `script FILE COMMAND...`.
fn script_command(args: &[String]) -> Option<String> {
    if let Some(command) = shell_c_command(args) {
        return Some(command);
    }
    let file = args.iter().position(|arg| !arg.starts_with('-'))?;
    let command = args[file + 1..].join(" ");
    shell_c_command(&args[file + 1..]).or_else(|| (!command.is_empty()).then_some(command))
}

/// The command string of `sh -c`. As in a real shell, `c` only says that the
/// first word after all the options is the command, so `-c -- CMD`,
/// `-c -e CMD` and `-co errexit CMD` all run `CMD`.
pub(super) fn shell_c_command(args: &[String]) -> Option<String> {
    let mut index = 0;
    let mut command_follows = false;
    while let Some(arg) = args.get(index) {
        if arg == "--" || arg == "-" {
            index += 1;
            break;
        }
        if matches!(arg.as_str(), "--rcfile" | "--init-file") {
            index += 2;
            continue;
        }
        if arg.starts_with("--") {
            index += 1;
            continue;
        }
        let Some(cluster) = arg.strip_prefix(['-', '+']) else {
            break;
        };
        command_follows |= arg.starts_with('-') && cluster.contains('c');
        // Each `o` or `O` takes one following word as an option name.
        let names = cluster.chars().filter(|ch| matches!(ch, 'o' | 'O')).count();
        index += 1 + names;
    }
    command_follows.then(|| args.get(index).cloned()).flatten()
}

pub(super) fn resolve_dir(cwd: &Path, target: &str) -> Option<PathBuf> {
    if target == "-" {
        return None;
    }
    expand(cwd, target)?.canonicalize().ok()
}

/// `target` as a full path, with a leading `~`, `$HOME` or `$PWD` filled in.
pub(in super::super) fn expand(cwd: &Path, target: &str) -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    for (name, base) in [
        ("~", home()),
        ("$HOME", home()),
        ("${HOME}", home()),
        ("$PWD", Some(cwd.to_path_buf())),
        ("${PWD}", Some(cwd.to_path_buf())),
    ] {
        match target.strip_prefix(name) {
            Some("") => return base,
            Some(rest) if rest.starts_with('/') => {
                return Some(base?.join(rest.trim_start_matches('/')));
            }
            _ => {}
        }
    }
    Some(cwd.join(target))
}

pub(super) fn basename(word: &str) -> &str {
    word.rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(word)
}

pub(super) fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|ch| ch == '_' || ch.is_ascii_alphabetic())
        && name
            .chars()
            .all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}
