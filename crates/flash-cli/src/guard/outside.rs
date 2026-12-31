//! Files outside the project that a Git command writes.
//!
//! A checkpoint holds the project only, so these are copied before Git runs,
//! into the stores `flash home` lists and restores from.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::guard::classify::{effective_working_dir, global_options};
use crate::guard::config::sanitize_git_probe;
use crate::guard::hook::gather_files;
use crate::home_files::{self, Store};
use crate::project;
use crate::trust;

/// Commands that take `--output` as `diff` does.
const DIFF_OUTPUT: &[&str] = &[
    "annotate",
    "blame",
    "diff",
    "diff-files",
    "diff-index",
    "diff-tree",
    "format-patch",
    "log",
    "range-diff",
    "reflog",
    "rev-list",
    "shortlog",
    "show",
    "stash",
    "whatchanged",
];

/// The longest label kept with a copy.
const LABEL: usize = 200;

/// Copy each existing file outside `root` that `args` is about to write.
/// `args` have their aliases expanded.
pub(crate) fn keep(home: &Path, real_git: &Path, args: &[OsString], root: &Path) -> Result<()> {
    if project::is_disabled(&project::vault_path(home, root)?) {
        return Ok(());
    }
    let globals = global_options(args);
    let Some((subcommand, rest)) = args[globals.len()..].split_first() else {
        return Ok(());
    };
    let Some(subcommand) = subcommand.to_str() else {
        return Ok(());
    };
    let cwd = effective_working_dir(&globals).map_err(anyhow::Error::msg)?;
    let named = named_files(real_git, &globals, subcommand, rest, &cwd, root)?;
    if named.is_empty() || !trust::setup_complete(home) {
        return Ok(());
    }
    let user = project::home_dir()?
        .canonicalize()
        .context("read the home folder")?;
    let root = resolved(root);
    let flash_home = resolved(home);
    let mut files: Vec<PathBuf> = Vec::new();
    for path in named {
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            continue;
        }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            continue;
        };
        let path = resolved(parent).join(name);
        // Git writes through a link, so what it leads to is kept too.
        let target = meta
            .is_symlink()
            .then(|| path.canonicalize().ok())
            .flatten();
        for file in std::iter::once(path).chain(target) {
            let ours = file.starts_with(&flash_home);
            let device = ["/dev", "/proc", "/sys"]
                .iter()
                .any(|dir| file.starts_with(dir));
            if !file.starts_with(&root) && !ours && !device && !files.contains(&file) {
                files.push(file);
            }
        }
    }
    let gathered = gather_files(&files);
    for (path, why) in &gathered.left_out {
        eprintln!(
            "flash: warning: {} is outside this project and was NOT copied ({why}), so what Git changes there cannot be undone",
            path.display()
        );
    }
    let mut label = String::from("guard: git");
    for arg in args {
        label.push(' ');
        label.push_str(&arg.to_string_lossy());
    }
    let label: String = label.chars().take(LABEL).collect();
    for store in home_files::STORES {
        let inside = store == Store::Home;
        let here: Vec<PathBuf> = gathered
            .files
            .iter()
            .filter(|file| file.starts_with(&user) == inside)
            .cloned()
            .collect();
        if here.is_empty() {
            continue;
        }
        let set = home_files::save(home, store, &store.base()?, &here, &label)?;
        if let Some((path, why)) = set.unreadable.first() {
            eprintln!(
                "flash: warning: {} could not be copied ({why}), so what Git changes there cannot be undone",
                path.display()
            );
        }
        if !set.kept.is_empty() {
            eprintln!(
                "flash: warning: copied {} file(s) outside this project before Git writes them; `flash home` lists copies, `flash home restore <id>` puts them back",
                set.kept.len()
            );
        }
    }
    Ok(())
}

fn resolved(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// The paths `subcommand` writes, whether or not they exist.
fn named_files(
    real_git: &Path,
    globals: &[OsString],
    subcommand: &str,
    rest: &[OsString],
    cwd: &Path,
    root: &Path,
) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    match subcommand {
        "archive" => {
            for value in values(rest, "output", "ou", Some('o')) {
                files.extend(spelled(&value).map(|path| cwd.join(path)));
            }
        }
        // Every word after `create` may be the file; a revision is not one.
        "bundle" => {
            for word in rest
                .iter()
                .skip_while(|arg| *arg != "create")
                .skip(1)
                .filter(|arg| !arg.as_bytes().starts_with(b"-"))
            {
                files.extend(spelled(word).map(|path| cwd.join(path)));
            }
        }
        "checkout-index" => {
            let prefixes = values(rest, "prefix", "pre", None);
            if !prefixes.is_empty() {
                let entries = index_entries(real_git, globals)?;
                // Git joins the prefix and the name as text, from the top.
                for prefix in prefixes.iter().flat_map(|prefix| spelled(prefix)) {
                    for entry in &entries {
                        let mut path = prefix.as_os_str().to_os_string();
                        path.push(entry);
                        files.push(root.join(path));
                    }
                }
            }
        }
        "config" => {
            let scope = |full: &str, least: &str| {
                rest.iter()
                    .filter_map(|arg| arg.to_str()?.strip_prefix("--"))
                    .any(|name| name.starts_with(least) && full.starts_with(name))
            };
            if scope("global", "gl") {
                files.extend(global_config());
            }
            if scope("system", "sy") {
                files.push(
                    std::env::var_os("GIT_CONFIG_SYSTEM")
                        .map_or_else(|| PathBuf::from("/etc/gitconfig"), PathBuf::from),
                );
            }
            for value in values(rest, "file", "fi", Some('f')) {
                files.extend(spelled(&value).map(|path| cwd.join(path)));
            }
        }
        // These add the repository to the user's own settings.
        "maintenance"
            if rest.iter().any(|arg| {
                matches!(
                    arg.to_str(),
                    Some("register" | "unregister" | "start" | "stop")
                )
            }) =>
        {
            files.extend(global_config());
        }
        _ if DIFF_OUTPUT.contains(&subcommand) => {
            for value in values(rest, "output", "output", None) {
                files.extend(spelled(&value).map(|path| cwd.join(path)));
            }
        }
        _ => {}
    }
    Ok(files)
}

/// What a long option (at least `least` of it typed) or a short one is given.
fn values(args: &[OsString], long: &str, least: &str, short: Option<char>) -> Vec<OsString> {
    let mut found = Vec::new();
    let mut args = args.iter().take_while(|arg| *arg != "--");
    while let Some(arg) = args.next() {
        let bytes = arg.as_bytes();
        let attached = |value: &[u8]| OsString::from_vec(value.to_vec());
        if let Some(option) = bytes.strip_prefix(b"--") {
            let mut parts = option.splitn(2, |byte| *byte == b'=');
            let name = parts.next().unwrap_or_default();
            if name.starts_with(least.as_bytes()) && long.as_bytes().starts_with(name) {
                match parts.next() {
                    Some(value) => found.push(attached(value)),
                    None => found.extend(args.next().cloned()),
                }
            }
        } else if let Some(flags) = bytes.strip_prefix(b"-")
            && let Some(short) = short
            && let Some(at) = flags.iter().position(|flag| char::from(*flag) == short)
        {
            match &flags[at + 1..] {
                [] => found.extend(args.next().cloned()),
                value => found.push(attached(value)),
            }
        }
    }
    found
}

/// `word` as written, and with a leading `~` or `$HOME` filled in: an agent
/// hook sees the line before the shell does.
fn spelled(word: &OsStr) -> impl Iterator<Item = PathBuf> {
    let bytes = word.as_bytes();
    let filled = [&b"~/"[..], b"$HOME/", b"${HOME}/"]
        .iter()
        .find_map(|start| bytes.strip_prefix(*start))
        .zip(std::env::var_os("HOME"))
        .map(|(rest, home)| {
            let mut path = home.into_vec();
            path.push(b'/');
            path.extend_from_slice(rest);
            PathBuf::from(OsString::from_vec(path))
        });
    // `-` is standard output.
    (word != "-" && !word.is_empty())
        .then(|| PathBuf::from(word))
        .into_iter()
        .chain(filled)
}

fn global_config() -> Vec<PathBuf> {
    if let Some(path) = std::env::var_os("GIT_CONFIG_GLOBAL") {
        return vec![PathBuf::from(path)];
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let shared = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".config")));
    home.map(|home| home.join(".gitconfig"))
        .into_iter()
        .chain(shared.map(|dir| dir.join("git/config")))
        .collect()
}

/// Every name in the index, from the top of the work tree.
fn index_entries(real_git: &Path, globals: &[OsString]) -> Result<Vec<OsString>> {
    let mut command = Command::new(real_git);
    command
        .args(globals)
        .args(["ls-files", "-z", "--full-name", "--", ":/"]);
    sanitize_git_probe(&mut command);
    let output = command.output().context("list the files Git would write")?;
    anyhow::ensure!(
        output.status.success(),
        "could not list the files Git would write"
    );
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| OsString::from_vec(name.to_vec()))
        .collect())
}
