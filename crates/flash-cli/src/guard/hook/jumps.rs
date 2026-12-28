//! Folders a line goes to without a `cd` naming them: jump tools (`zoxide`,
//! `z`, `autojump`, `fasd`), and the person's own shell functions and aliases.
//!
//! Nothing is run. The jump tools' databases and the shell start-up files are
//! read, and every folder a jump could mean is taken, since which one the tool
//! would pick cannot be told for certain.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::parse;

/// The most folders one jump stands for; the likeliest are kept.
const MOST: usize = 12;
/// A longer function is a tool's machinery, not a way to get somewhere.
const LONGEST_FUNCTION: usize = 30;
const LARGEST_RC: u64 = 64 * 1024;
const LARGEST_DATABASE: u64 = 4 * 1024 * 1024;
const MOST_RC: usize = 32;
const DEEPEST: usize = 3;

/// The names jump tools give their commands unless told otherwise.
const JUMPS: &[&str] = &["z", "zi", "zz", "j", "jc", "jo", "jco", "cdi"];

const START_UP: &[&str] = &[
    ".bashrc",
    ".bash_aliases",
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zsh_aliases",
    ".config/fish/config.fish",
];

#[derive(Default)]
pub(super) struct Jumped {
    /// Folders the line may go to.
    pub(super) dirs: Vec<PathBuf>,
    /// The bodies of the functions and aliases the line runs.
    pub(super) bodies: Vec<String>,
    /// A jump goes somewhere that cannot be worked out.
    pub(super) lost: bool,
}

/// What the start-up files define.
#[derive(Default)]
struct Shell {
    functions: HashMap<String, String>,
    values: HashMap<String, String>,
    /// Further names for jump commands, from `zoxide init --cmd` and `_Z_CMD`.
    jumps: Vec<String>,
}

pub(super) fn jumped(line: &str, cwd: &Path, home: &Path) -> Jumped {
    let mut out = Jumped::default();
    let commands = parse::simple_words(line);
    if commands.is_empty() {
        return out;
    }
    let shell = Shell::load(home);
    follow(&commands, cwd, home, &shell, 0, &mut out);
    out.dirs.retain(|dir| dir != cwd);
    out
}

fn follow(
    commands: &[Vec<String>],
    cwd: &Path,
    home: &Path,
    shell: &Shell,
    depth: usize,
    out: &mut Jumped,
) {
    for words in commands {
        let skipped = words
            .iter()
            .take_while(|word| matches!(word.as_str(), "builtin" | "command" | "noglob"))
            .count();
        let Some((name, args)) = words[skipped..].split_first() else {
            continue;
        };
        let mut found = false;
        if let Some(body) = shell.functions.get(name)
            && depth < DEEPEST
        {
            found = true;
            run_body(&substitute(body, args, shell), cwd, home, shell, depth, out);
        }
        if JUMPS.contains(&name.as_str()) || shell.jumps.iter().any(|jump| jump == name) {
            look_up(args, cwd, home, shell, found, out);
        } else if matches!(name.as_str(), "cd" | "pushd")
            && shell.jumps.iter().any(|jump| jump == "cd")
            && args
                .first()
                .is_some_and(|arg| parse::expand(cwd, arg).is_some_and(|path| !path.is_dir()))
        {
            look_up(args, cwd, home, shell, true, out);
        } else if !found && args.is_empty() {
            // `..`, and a folder typed on its own where the shell takes that
            // as a `cd`.
            let dir = match name.as_str() {
                ".." => cwd.parent().map(Path::to_path_buf),
                "..." => cwd.ancestors().nth(2).map(Path::to_path_buf),
                "...." => cwd.ancestors().nth(3).map(Path::to_path_buf),
                _ if name.contains('/') || name == "~" => {
                    parse::expand(cwd, name).filter(|path| path.is_dir())
                }
                _ => None,
            };
            if let Some(dir) = dir {
                add(out, dir);
            }
        }
    }
}

/// Follow what a function or alias does.
fn run_body(body: &str, cwd: &Path, home: &Path, shell: &Shell, depth: usize, out: &mut Jumped) {
    let scan = parse::scan(body, cwd);
    out.lost |= scan.lost;
    for dir in scan.dirs.into_iter().chain([scan.end]) {
        add(out, dir);
    }
    out.bodies.push(body.to_string());
    follow(&parse::simple_words(body), cwd, home, shell, depth + 1, out);
}

fn add(out: &mut Jumped, dir: PathBuf) {
    if let Ok(real) = dir.canonicalize()
        && real.is_dir()
        && !out.dirs.contains(&real)
    {
        out.dirs.push(real);
    }
}

/// The folders a jump command given `args` may go to.
fn look_up(
    args: &[String],
    cwd: &Path,
    home: &Path,
    shell: &Shell,
    explained: bool,
    out: &mut Jumped,
) {
    // Listing and printing go nowhere.
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-l" | "-e" | "--help" | "-h"))
    {
        return;
    }
    let keywords: Vec<String> = args
        .iter()
        .filter(|arg| !arg.starts_with('-'))
        .map(|arg| substitute(arg, &[], shell).to_lowercase())
        .collect();
    let Some(last) = keywords.last() else {
        return;
    };
    // A jump tool goes to a folder that is there before it guesses.
    if keywords.len() == 1
        && let Some(path) = parse::expand(cwd, &args[args.len() - 1])
        && path.is_dir()
    {
        add(out, path);
        return;
    }
    let (entries, found_database) = database(home, shell);
    let mut matching: Vec<(bool, f64, PathBuf)> = entries
        .into_iter()
        .filter_map(|(path, weight)| {
            let text = path.to_string_lossy().to_lowercase();
            let mut rest = text.as_str();
            for keyword in &keywords {
                let at = rest.find(keyword.as_str())?;
                rest = &rest[at + keyword.len()..];
            }
            let in_name = text.rsplit('/').next().is_some_and(|name| {
                name.contains(last.rsplit('/').next().unwrap_or(last.as_str()))
            });
            path.is_dir().then_some((in_name, weight, path))
        })
        .collect();
    matching.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    out.lost |= matching.len() > MOST || (matching.is_empty() && found_database && !explained);
    for (_, _, path) in matching.into_iter().take(MOST) {
        add(out, path);
    }
}

/// Every folder the jump tools have noted, with how likely each is, and
/// whether there was a database at all.
fn database(home: &Path, shell: &Shell) -> (Vec<(PathBuf, f64)>, bool) {
    let value = |name: &str| -> Option<PathBuf> {
        let text = shell
            .values
            .get(name)
            .cloned()
            .or_else(|| std::env::var(name).ok())?;
        parse::expand(home, &substitute(&text, &[], shell))
    };
    let data = value("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
    let mac = home.join("Library/Application Support");
    let zoxide: Vec<PathBuf> = value("_ZO_DATA_DIR")
        .into_iter()
        .chain([data.join("zoxide"), mac.join("zoxide")])
        .map(|dir| dir.join("db.zo"))
        .collect();
    // `path|rank|time`: z, zsh-z, z.lua, fasd and fish's z.
    let lines: Vec<PathBuf> = ["_Z_DATA", "_ZL_DATA", "ZSHZ_DATA", "_FASD_DATA"]
        .iter()
        .filter_map(|name| value(name))
        .chain([
            home.join(".z"),
            home.join(".zlua"),
            home.join(".fasd"),
            data.join("z/data"),
        ])
        .collect();
    // `weight<tab>path`.
    let autojump = [
        data.join("autojump/autojump.txt"),
        home.join("Library/autojump/autojump.txt"),
    ];
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |age| age.as_secs());
    let weigh = |rank: f64, at: u64| {
        let age = now.saturating_sub(at);
        rank * match age {
            0..3600 => 4.0,
            3600..86400 => 2.0,
            86400..604_800 => 0.5,
            _ => 0.25,
        }
    };
    let mut entries = Vec::new();
    let mut found = false;
    for path in &zoxide {
        if let Some(bytes) = read_small(path, LARGEST_DATABASE) {
            found = true;
            entries.extend(
                zoxide_entries(&bytes)
                    .into_iter()
                    .map(|(path, rank, at)| (path, weigh(rank, at))),
            );
        }
    }
    for path in &lines {
        if let Some(bytes) = read_small(path, LARGEST_DATABASE) {
            found = true;
            entries.extend(String::from_utf8_lossy(&bytes).lines().filter_map(|line| {
                let mut parts = line.rsplitn(3, '|');
                let at = parts.next()?.trim().parse().ok()?;
                let rank = parts.next()?.parse().ok()?;
                Some((PathBuf::from(parts.next()?), weigh(rank, at)))
            }));
        }
    }
    for path in &autojump {
        if let Some(bytes) = read_small(path, LARGEST_DATABASE) {
            found = true;
            entries.extend(String::from_utf8_lossy(&bytes).lines().filter_map(|line| {
                let (rank, path) = line.split_once('\t')?;
                Some((PathBuf::from(path), rank.parse().ok()?))
            }));
        }
    }
    (entries, found)
}

/// zoxide's database: a version, then a list of path, rank and time.
fn zoxide_entries(bytes: &[u8]) -> Vec<(PathBuf, f64, u64)> {
    let mut entries = Vec::new();
    let Some(mut rest) = bytes.strip_prefix(&3u32.to_le_bytes()) else {
        return entries;
    };
    let count = number(&mut rest).map_or(0, u64::from_le_bytes);
    for _ in 0..count {
        let Some(entry) = entry(&mut rest) else {
            break;
        };
        entries.push(entry);
    }
    entries
}

fn number(rest: &mut &[u8]) -> Option<[u8; 8]> {
    let (number, after) = rest.split_first_chunk::<8>()?;
    *rest = after;
    Some(*number)
}

fn entry(rest: &mut &[u8]) -> Option<(PathBuf, f64, u64)> {
    let length = usize::try_from(u64::from_le_bytes(number(rest)?)).ok()?;
    let (path, after) = rest.split_at_checked(length)?;
    *rest = after;
    Some((
        PathBuf::from(String::from_utf8_lossy(path).into_owned()),
        f64::from_le_bytes(number(rest)?),
        u64::from_le_bytes(number(rest)?),
    ))
}

fn read_small(path: &Path, most: u64) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > most {
        return None;
    }
    fs::read(path).ok()
}

impl Shell {
    fn load(home: &Path) -> Self {
        let mut shell = Self::default();
        let dot = std::env::var_os("ZDOTDIR").map(PathBuf::from);
        let mut files: Vec<PathBuf> = START_UP.iter().map(|name| home.join(name)).collect();
        files.extend(
            dot.iter()
                .flat_map(|dir| [dir.join(".zshenv"), dir.join(".zshrc")]),
        );
        let mut at = 0;
        while at < files.len() && at < MOST_RC {
            let path = files[at].clone();
            at += 1;
            let Some(bytes) = read_small(&path, LARGEST_RC) else {
                continue;
            };
            for sourced in shell.read(&String::from_utf8_lossy(&bytes)) {
                let sourced = substitute(&sourced, &[], &shell);
                if let Some(sourced) = parse::expand(home, &sourced)
                    && !files.contains(&sourced)
                {
                    files.push(sourced);
                }
            }
        }
        // fish loads a function from the file named after it.
        let functions = home.join(".config/fish/functions");
        for entry in fs::read_dir(functions).into_iter().flatten().flatten() {
            if let Some(bytes) = read_small(&entry.path(), LARGEST_RC) {
                shell.read(&String::from_utf8_lossy(&bytes));
            }
        }
        shell
    }

    /// Note what `text` defines, and return the files it sources.
    fn read(&mut self, text: &str) -> Vec<String> {
        let mut sourced = Vec::new();
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let line = line.trim();
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            self.note_jump_names(line);
            if let Some((name, first)) = function_start(line) {
                let braced = first.is_some();
                let body = function_body(first.unwrap_or_default(), braced, &mut lines);
                if body.lines().count() <= LONGEST_FUNCTION {
                    self.functions.insert(name, body);
                }
                continue;
            }
            for words in parse::simple_words_and_values(line) {
                let Some((first, args)) = words.split_first() else {
                    continue;
                };
                match first.as_str() {
                    "alias" => self.alias(args),
                    "." | "source" => sourced.extend(args.first().cloned()),
                    "export" | "set" | "declare" | "typeset" => {
                        for arg in args {
                            self.value(arg);
                        }
                        // fish: `set -gx NAME value`.
                        if first == "set" {
                            let mut plain = args.iter().filter(|arg| !arg.starts_with('-'));
                            if let (Some(name), Some(value)) = (plain.next(), plain.next()) {
                                self.values.insert(name.clone(), value.clone());
                            }
                        }
                    }
                    word => self.value(word),
                }
            }
        }
        sourced
    }

    fn value(&mut self, word: &str) {
        if let Some((name, value)) = word.split_once('=')
            && !name.is_empty()
            && name
                .chars()
                .all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
        {
            self.values.insert(name.to_string(), value.to_string());
        }
    }

    fn alias(&mut self, args: &[String]) {
        let mut args = args.iter().filter(|arg| !arg.starts_with('-'));
        while let Some(word) = args.next() {
            if let Some((name, body)) = word.split_once('=') {
                self.functions.insert(name.to_string(), body.to_string());
            } else {
                // fish: `alias name 'body'`.
                let body = args.next().cloned().unwrap_or_default();
                self.functions.insert(word.clone(), body);
            }
        }
    }

    fn note_jump_names(&mut self, line: &str) {
        let words: Vec<&str> = line
            .split(|ch: char| ch.is_whitespace() || "\"'()=$`".contains(ch))
            .filter(|word| !word.is_empty())
            .collect();
        let named = if words.contains(&"zoxide") && words.contains(&"init") {
            words
                .iter()
                .position(|word| *word == "--cmd")
                .and_then(|at| words.get(at + 1))
        } else if words.contains(&"_Z_CMD") {
            words
                .iter()
                .position(|word| *word == "_Z_CMD")
                .and_then(|at| words.get(at + 1))
        } else {
            None
        };
        if let Some(name) = named {
            self.jumps.push((*name).to_string());
            self.jumps.push(format!("{name}i"));
        }
    }
}

/// `name() {`, `function name {` and fish's `function name`. The second part is
/// what follows the `{`, or nothing for a fish function.
fn function_start(line: &str) -> Option<(String, Option<&str>)> {
    let named = |name: &str| {
        !name.is_empty()
            && name
                .chars()
                .all(|ch| ch.is_alphanumeric() || "_-.:".contains(ch))
    };
    if let Some(rest) = line.strip_prefix("function ") {
        let rest = rest.trim_start();
        let end = rest
            .find(|ch: char| ch.is_whitespace() || ch == '(' || ch == '{')
            .unwrap_or(rest.len());
        let (name, rest) = rest.split_at(end);
        let after = rest.trim_start().trim_start_matches("()").trim_start();
        return named(name).then(|| (name.to_string(), after.strip_prefix('{')));
    }
    let (name, rest) = line.split_once('(')?;
    let after = rest.trim_start().strip_prefix(')')?.trim_start();
    let name = name.trim_end();
    if !named(name) {
        return None;
    }
    if after.is_empty() {
        // The `{` is on the next line, and is taken as part of the body.
        return Some((name.to_string(), Some("")));
    }
    Some((name.to_string(), Some(after.strip_prefix('{')?)))
}

/// The lines up to the `}` or, for fish, the `end` that closes a function.
fn function_body<'a>(
    first: &str,
    braced: bool,
    lines: &mut impl Iterator<Item = &'a str>,
) -> String {
    let mut body = String::new();
    let mut open = 1usize;
    let mut line = first;
    let mut opened_later = braced && first.is_empty();
    loop {
        let mut cut = None;
        if braced {
            let mut quote = None;
            for (at, ch) in line.char_indices() {
                match (quote, ch) {
                    (None, '"' | '\'') => quote = Some(ch),
                    (Some(q), _) if q == ch => quote = None,
                    (None, '{') if opened_later => opened_later = false,
                    (None, '{') => open += 1,
                    (None, '}') => {
                        open -= 1;
                        if open == 0 {
                            cut = Some(at);
                            break;
                        }
                    }
                    _ => {}
                }
            }
        } else {
            let word = line.split_whitespace().next().unwrap_or_default();
            if matches!(
                word,
                "if" | "for" | "while" | "switch" | "begin" | "function"
            ) {
                open += 1;
            } else if word == "end" || word == "end;" {
                open -= 1;
                if open == 0 {
                    cut = Some(0);
                }
            }
        }
        body.push_str(&line[..cut.unwrap_or(line.len())]);
        body.push('\n');
        if cut.is_some() || body.len() as u64 > LARGEST_RC {
            return body;
        }
        match lines.next() {
            Some(next) => line = next.trim(),
            None => return body,
        }
    }
}

/// Fill in a function's arguments and the values the start-up files set.
fn substitute(text: &str, args: &[String], shell: &Shell) -> String {
    let all = args.join(" ");
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, used) = match after.strip_prefix('{') {
            Some(inner) => match inner.find('}') {
                Some(end) => (&inner[..end], end + 2),
                None => ("", 0),
            },
            None => {
                let end = after
                    .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                    .unwrap_or(after.len());
                match after.chars().next() {
                    Some('@' | '*') => (&after[..1], 1),
                    Some(ch) if ch.is_ascii_digit() => (&after[..1], 1),
                    _ => (&after[..end], end),
                }
            }
        };
        let filled = match name {
            "@" | "*" => Some(all.clone()),
            "argv" => match after[used..].strip_prefix('[') {
                // fish: `$argv[1]`.
                Some(index) => {
                    let end = index.find(']').unwrap_or(0);
                    let number: usize = index[..end].parse().unwrap_or(0);
                    let value = number.checked_sub(1).and_then(|n| args.get(n));
                    out.push_str(value.map_or("", String::as_str));
                    rest = &index[(end + 1).min(index.len())..];
                    continue;
                }
                None => Some(all.clone()),
            },
            // The shell fills these in itself, and so does the reader.
            "HOME" | "PWD" => None,
            _ => match name.parse::<usize>() {
                Ok(number) => Some(
                    number
                        .checked_sub(1)
                        .and_then(|n| args.get(n))
                        .cloned()
                        .unwrap_or_default(),
                ),
                Err(_) => shell.values.get(name).cloned(),
            },
        };
        match filled {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[at..at + 1 + used]),
        }
        rest = &after[used..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[path = "jumps_tests.rs"]
mod tests;
