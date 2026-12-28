//! Where programs in other languages go.
//!
//! A `chdir` in a Python, Node, Ruby, Perl or PHP program is in no shell line.
//! The code is read, not run, for the folders it changes to, the commands it
//! starts, and the files it names if it can change them.

use std::fs;
use std::path::{Path, PathBuf};

use super::parse;
use super::remote::quote;

const LARGEST: u64 = 256 * 1024;

/// Names that start another program.
const STARTS: &[&str] = &[
    "system",
    "popen",
    "Popen",
    "subprocess",
    "exec",
    "execSync",
    "execFileSync",
    "execFile",
    "spawn",
    "spawnSync",
    "check_call",
    "check_output",
    "shell_exec",
    "passthru",
    "qx",
    "child_process",
    "Open3",
];

/// Names that change files.
const CHANGES: &[&str] = &[
    "remove",
    "unlink",
    "rmtree",
    "rmdir",
    "rename",
    "replace",
    "move",
    "write",
    "truncate",
    "writeFile",
    "writeFileSync",
    "unlinkSync",
    "rmSync",
    "rmdirSync",
    "renameSync",
    "truncateSync",
    "write_text",
    "write_bytes",
    "rm_rf",
    "rm_r",
    "rm",
    "delete",
    "file_put_contents",
    "copyfile",
    "copytree",
    "copyFileSync",
];

/// The names programs use for their own file.
const OWN_FILE: &[&str] = &["__file__", "__FILE__", "__filename"];
const OWN_FOLDER: &[&str] = &["__dirname", "__dir__", "__DIR__"];

#[derive(Debug, PartialEq)]
enum Token {
    Text(String),
    Name(String),
    Mark(char),
    End,
}

#[derive(Default)]
pub(super) struct Programs {
    /// Shell lines to treat as run from the folder beside each.
    pub(super) lines: Vec<(String, PathBuf)>,
    /// A program changes files after going somewhere it does not spell out.
    pub(super) lost: bool,
}

struct Source {
    code: String,
    file: Option<PathBuf>,
    cwd: PathBuf,
    hash_comments: bool,
    slash_comments: bool,
}

/// The programs `line` runs from `cwd`.
pub(super) fn programs(line: &str, cwd: &Path, user_home: &Path) -> Programs {
    let mut out = Programs::default();
    let scan = parse::scan(line, cwd);
    for run in &scan.runs {
        if let Some(source) = interpreted(line, &run.program, &run.args, &run.cwd) {
            read(&source, user_home, &mut out);
        }
    }
    // A program run by its own name says in its first line what reads it.
    for script in &scan.scripts {
        if script.by_name
            && let Some(path) = parse::expand(&script.cwd, &script.word)
            && let Some(code) = small(&path)
            && let Some(first) = code.lines().next().filter(|line| line.starts_with("#!"))
            && let Some(program) = first
                .split(['/', ' '])
                .find(|word| language(word).is_some())
        {
            let (hash, slash) = language(program).unwrap_or((true, false));
            let source = Source {
                code,
                file: Some(path),
                cwd: script.cwd.clone(),
                hash_comments: hash,
                slash_comments: slash,
            };
            read(&source, user_home, &mut out);
        }
    }
    out
}

/// Whether comments start with `#`, with `//`, or both.
fn language(program: &str) -> Option<(bool, bool)> {
    let name = program.trim_end_matches(|ch: char| ch.is_ascii_digit() || ch == '.');
    match name {
        "python" | "pypy" | "ruby" | "perl" => Some((true, false)),
        "node" | "nodejs" | "deno" | "bun" | "tsx" | "ts-node" => Some((false, true)),
        "php" => Some((true, true)),
        _ => None,
    }
}

fn interpreted(line: &str, program: &str, args: &[String], cwd: &Path) -> Option<Source> {
    let (hash_comments, slash_comments) = language(program)?;
    let source = |code, file| {
        Some(Source {
            code,
            file,
            cwd: cwd.to_path_buf(),
            hash_comments,
            slash_comments,
        })
    };
    let inline: &[&str] = if program.starts_with("python") || program.starts_with("pypy") {
        &["-c"]
    } else if program.starts_with("php") {
        &["-r"]
    } else {
        &["-e", "-E", "-pe", "-ne", "-p", "--eval", "--print", "eval"]
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if inline.contains(&arg.as_str()) {
            return source(args.next()?.clone(), None);
        }
        if arg.starts_with('-') {
            continue;
        }
        if let Some(path) = parse::expand(cwd, arg)
            && let Some(code) = small(&path)
        {
            return source(code, Some(path));
        }
        // `deno run`, `bun run`.
        if arg != "run" {
            break;
        }
    }
    // Code piped or written in from the line itself.
    line.contains("<<")
        .then(|| source(line.to_string(), None))
        .flatten()
}

fn small(path: &Path) -> Option<String> {
    // An installed tool's own code, not something the line set out to run.
    if path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some("node_modules" | "site-packages")
        )
    }) {
        return None;
    }
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > LARGEST {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    (!text.contains('\0')).then_some(text)
}

fn tokens(source: &Source) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = source.code.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' | '"' | '`' => {
                let mut text = String::new();
                while let Some(next) = chars.next() {
                    match next {
                        '\\' => text.extend(chars.next()),
                        _ if next == ch => break,
                        // An unclosed quote was not the start of a string.
                        '\n' if ch != '`' => break,
                        _ => text.push(next),
                    }
                }
                out.push(Token::Text(text));
            }
            '#' if source.hash_comments => while chars.next_if(|next| *next != '\n').is_some() {},
            '/' if source.slash_comments && chars.peek() == Some(&'/') => {
                while chars.next_if(|next| *next != '\n').is_some() {}
            }
            '/' if source.slash_comments && chars.next_if_eq(&'*').is_some() => {
                let mut last = ' ';
                for next in chars.by_ref() {
                    if last == '*' && next == '/' {
                        break;
                    }
                    last = next;
                }
            }
            '\n' | ';' => out.push(Token::End),
            _ if ch == '_' || ch.is_alphabetic() => {
                let mut name = String::from(ch);
                while let Some(next) = chars.next_if(|next| *next == '_' || next.is_alphanumeric())
                {
                    name.push(next);
                }
                out.push(Token::Name(name));
            }
            _ if ch.is_whitespace() => {}
            _ => out.push(Token::Mark(ch)),
        }
    }
    out
}

/// The tokens of one argument, from `tokens[0]` to where it ends.
fn argument(tokens: &[Token]) -> &[Token] {
    let mut depth = 0usize;
    for (at, token) in tokens.iter().enumerate() {
        match token {
            Token::Mark('(' | '[' | '{') => depth += 1,
            Token::Mark(')' | ']' | '}') if depth == 0 => return &tokens[..at],
            Token::Mark(')' | ']' | '}') => depth -= 1,
            Token::Mark(',') | Token::End if depth == 0 => return &tokens[..at],
            _ => {}
        }
    }
    tokens
}

enum Folder {
    At(PathBuf),
    /// Where it already is.
    Same,
    Unknown,
}

/// The folder an argument of `chdir` or `cwd=` names.
fn folder(tokens: &[Token], source: &Source, user_home: &Path) -> Folder {
    let names = |wanted: &[&str]| {
        tokens
            .iter()
            .filter(|token| matches!(token, Token::Name(name) if wanted.contains(&name.as_str())))
            .count()
    };
    let texts: Vec<&str> = tokens
        .iter()
        .filter_map(|token| match token {
            Token::Text(text) if text != "HOME" && !text.is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let own_folder = source.file.as_deref().and_then(Path::parent);
    // `$0` in Perl reads as a mark and a digit.
    let perl_self = tokens
        .windows(2)
        .any(|pair| matches!(pair, [Token::Mark('$'), Token::Mark('0')]));
    let mut base = None;
    if names(OWN_FILE) > 0 || perl_self {
        // Each `dirname` or `.parent` goes one folder up from the file.
        let up = names(&["dirname", "parent"]).max(1);
        base = source
            .file
            .as_deref()
            .and_then(|file| file.ancestors().nth(up))
            .map(Path::to_path_buf);
    } else if names(OWN_FOLDER) > 0 {
        base = own_folder.map(Path::to_path_buf);
    } else if names(&["homedir", "home", "HOME", "Dir_home"]) > 0
        || tokens.contains(&Token::Text("HOME".to_string()))
    {
        base = Some(user_home.to_path_buf());
    }
    if base.is_none() && texts.is_empty() {
        let stays = names(&["getcwd", "cwd", "pwd"]) > 0;
        return if stays { Folder::Same } else { Folder::Unknown };
    }
    let joined = base.is_some();
    let mut path = base.unwrap_or_else(|| source.cwd.clone());
    for text in texts {
        // `__dirname + '/x'` is under the folder, not at the top.
        let text = if joined {
            text.trim_start_matches('/')
        } else {
            text
        };
        let text = match text.strip_prefix('~') {
            Some(rest) => {
                path = user_home.to_path_buf();
                rest.trim_start_matches('/')
            }
            None => text,
        };
        path.push(text);
    }
    match path.canonicalize() {
        Ok(path) if path.is_dir() => Folder::At(path),
        // Not there yet, so there is nothing in it to lose.
        _ => Folder::Same,
    }
}

fn read(source: &Source, user_home: &Path, out: &mut Programs) {
    let tokens = tokens(source);
    let has = |wanted: &[&str]| {
        tokens
            .iter()
            .any(|token| matches!(token, Token::Name(name) if wanted.contains(&name.as_str())))
    };
    let writes = tokens.windows(3).any(|three| {
        matches!(three, [_, Token::Mark(','), Token::Text(mode)]
            if matches!(mode.as_str(), "w" | "a" | "wb" | "ab" | "w+" | "a+" | ">" | ">>"))
    });
    let changes = writes || has(CHANGES);
    let starts = has(STARTS) || tokens.contains(&Token::Mark('`'));

    let mut bases = vec![source.cwd.clone()];
    let mut unknown = false;
    for (at, token) in tokens.iter().enumerate() {
        let Token::Name(name) = token else { continue };
        let rest = &tokens[at + 1..];
        let argument = match name.as_str() {
            "chdir" => match rest.first() {
                Some(Token::Mark('(')) => argument(&rest[1..]),
                // Ruby and Perl may leave the brackets out.
                Some(Token::Text(_) | Token::Name(_)) => argument(rest),
                _ => continue,
            },
            "cwd" if matches!(rest.first(), Some(Token::Mark('=' | ':'))) => argument(&rest[1..]),
            _ => continue,
        };
        match folder(argument, source, user_home) {
            Folder::At(path) if !bases.contains(&path) => bases.push(path),
            Folder::Unknown => unknown = true,
            _ => {}
        }
    }
    out.lost |= unknown && (changes || starts);

    // A program with no name of its own, so that the folder is saved.
    for base in &bases[1..] {
        out.lines.push(("flash-program".to_string(), base.clone()));
    }

    if starts {
        let mut list: Vec<String> = Vec::new();
        let mut listing = false;
        for token in &tokens {
            match token {
                Token::Mark('[') => {
                    listing = true;
                    list.clear();
                }
                Token::Mark(']') if listing => {
                    listing = false;
                    if list.len() > 1 {
                        let line = list.iter().map(|word| quote(word)).collect::<Vec<_>>();
                        run_from(&bases, &line.join(" "), out);
                    }
                }
                Token::Mark(',') | Token::End => {}
                Token::Text(text) => {
                    if listing {
                        list.push(text.clone());
                    }
                    if text.contains([' ', ';', '\n']) {
                        run_from(&bases, text, out);
                    }
                }
                _ => listing = false,
            }
        }
    }

    if changes {
        for base in &bases {
            let named: Vec<String> = tokens
                .iter()
                .filter_map(|token| match token {
                    Token::Text(text) => Some(text),
                    _ => None,
                })
                .filter(|text| {
                    !text.is_empty() && text.len() < 1024 && !text.contains(['\n', '*', '$'])
                })
                .filter(|text| {
                    parse::expand(base, text)
                        .and_then(|path| path.canonicalize().ok())
                        // Never a whole home or system folder.
                        .is_some_and(|path| {
                            !user_home.starts_with(&path)
                                && !base.starts_with(&path)
                                && path.components().count() > 2
                        })
                })
                .map(|text| quote(text))
                .collect();
            if !named.is_empty() {
                out.lines
                    .push((format!("flash-program {}", named.join(" ")), base.clone()));
            }
        }
    }
}

fn run_from(bases: &[PathBuf], line: &str, out: &mut Programs) {
    for base in bases {
        out.lines.push((line.to_string(), base.clone()));
    }
}

#[cfg(test)]
#[path = "programs_tests.rs"]
mod tests;
