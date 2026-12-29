//! What a call may change that no project snapshot holds.
//!
//! Flash saves projects: Git repositories and folders it has enrolled. The home
//! folder itself and plain folders in it are in none. This finds what is at
//! risk there, so that the hook can copy it first.

use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use super::parse::{self, Found};
use super::patch::real_path;
use crate::project;

/// Folders the whole system or every user shares. One is never copied whole,
/// and a bare variable in one is not taken to mean everything in it.
const SHARED: &[&str] = &[
    "/",
    "/Applications",
    "/Library",
    "/System",
    "/Users",
    "/Volumes",
    "/bin",
    "/boot",
    "/etc",
    "/home",
    "/lib",
    "/lib64",
    "/media",
    "/mnt",
    "/opt",
    "/private",
    "/private/etc",
    "/private/tmp",
    "/private/var",
    "/run",
    "/sbin",
    "/srv",
    "/tmp",
    "/usr",
    "/usr/local",
    "/var",
    "/var/tmp",
];

/// The most entries one pattern stands for.
const MOST_MATCHES: usize = 2000;

/// Devices and kernel files hold nothing a call could lose.
const NOT_FILES: &[&str] = &["/dev", "/proc", "/sys"];

/// The parts of the home folder a call may change that are in no project, and
/// what it may change outside the home folder.
#[derive(Default)]
pub(crate) struct AtRisk {
    pub(crate) user: PathBuf,
    /// Projects Flash saves.
    pub(crate) roots: Vec<PathBuf>,
    /// Existing files and folders the call names.
    pub(crate) named: Vec<PathBuf>,
    /// Folders where a program that may write runs.
    pub(crate) ran_in: Vec<PathBuf>,
    /// Existing files and folders the call names outside both the home folder
    /// and every project.
    pub(crate) outside: Vec<PathBuf>,
    /// Folders out there where a program that may write runs. These are only
    /// reported.
    pub(crate) outside_ran_in: Vec<PathBuf>,
    /// The line being read runs something as another user.
    elevated: bool,
}

impl AtRisk {
    fn load(flash_home: &Path) -> Option<Self> {
        let user = project::home_dir().ok()?.canonicalize().ok()?;
        let roots = project::enrolled_projects_report(flash_home)
            .ok()?
            .projects
            .into_iter()
            .filter_map(|project| project.workspace.canonicalize().ok())
            .collect();
        Some(Self {
            user,
            roots,
            ..Self::default()
        })
    }

    fn misses(&self, real: &Path) -> bool {
        real.starts_with(&self.user) && !self.roots.iter().any(|root| real.starts_with(root))
    }

    /// Keep `real`, if it is outside what Flash looks after at all and the
    /// call could change it. `whole`: all of it is named, not just run in.
    fn note_outside(&mut self, real: &Path, whole: bool) {
        let ignored = real.starts_with(&self.user)
            || self.roots.iter().any(|root| real.starts_with(root))
            || NOT_FILES.iter().any(|dir| real.starts_with(dir));
        let within_reach = self.elevated || changeable(real, &self.user);
        let list = if whole {
            &mut self.outside
        } else {
            &mut self.outside_ran_in
        };
        if !ignored && within_reach && !list.iter().any(|seen| seen == real) {
            list.push(real.to_path_buf());
        }
    }

    /// Whether `dir` is too broad to be taken as a whole: the home folder, one
    /// holding it, or a system folder.
    pub(super) fn broad(&self, dir: &Path) -> bool {
        self.user.starts_with(dir) || SHARED.iter().any(|shared| dir == Path::new(shared))
    }

    fn name(&mut self, path: PathBuf) {
        if !self.named.contains(&path) {
            self.named.push(path);
        }
    }

    fn run_in(&mut self, dir: PathBuf) {
        if !self.ran_in.contains(&dir) {
            self.ran_in.push(dir);
        }
    }

    fn found_any(self) -> Option<Self> {
        let any = [
            &self.named,
            &self.ran_in,
            &self.outside,
            &self.outside_ran_in,
        ]
        .iter()
        .any(|list| !list.is_empty());
        any.then_some(self)
    }

    /// `path` as a message shows it.
    pub(crate) fn shown(&self, path: &Path) -> String {
        match path.strip_prefix(&self.user) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }
}

/// Whether the owner of `home` could change `path` or remove it: without this,
/// every system file a line only reads would be reported. A group that may
/// write counts, whoever is in it.
fn changeable(path: &Path, home: &Path) -> bool {
    let Ok(owner) = home.metadata().map(|meta| meta.uid()) else {
        return true;
    };
    [Some(path), path.parent()]
        .into_iter()
        .flatten()
        .filter_map(|place| place.metadata().ok())
        .any(|meta| meta.uid() == owner || meta.mode() & 0o022 != 0)
}

/// Whether a word of `line` is a program that runs others as another user.
fn elevates(line: &str) -> bool {
    line.split(|ch: char| ch.is_whitespace() || ";&|()'\"".contains(ch))
        .filter_map(|word| word.rsplit('/').next())
        .any(|word| matches!(word, "sudo" | "doas" | "su" | "pkexec"))
}

/// What `rm` under `flash run` takes that no project snapshot holds.
pub(crate) fn at_risk_by_targets(targets: &[&Path], flash_home: &Path) -> Option<AtRisk> {
    let mut risk = AtRisk::load(flash_home)?;
    for target in targets {
        // A link is taken as itself, not as what it points to.
        let Some((parent, name)) = target.parent().zip(target.file_name()) else {
            continue;
        };
        let real = real_path(parent).join(name);
        if real.symlink_metadata().is_err() {
            continue;
        }
        if risk.misses(&real) {
            risk.name(real);
        } else {
            risk.note_outside(&real, true);
        }
    }
    risk.found_any()
}

/// What `lines` put at risk, each run from its folder. Call it after the save,
/// so that a project a line reaches counts as saved.
pub(crate) fn at_risk_by_lines(lines: &[(&str, &Path)], flash_home: &Path) -> Option<AtRisk> {
    let mut risk = AtRisk::load(flash_home)?;
    for (line, dir) in lines {
        if parse::is_read_only(line) {
            continue;
        }
        let found = parse::scan(line, dir);
        risk.elevated = elevates(line);
        note_named(&mut risk, &found);
        note_runs(&mut risk, &found);
    }
    risk.found_any()
}

/// The same for an edit of `targets`, as `resolve_targets` returns them. An
/// edit that names no file is judged by the folder it runs in.
pub(crate) fn at_risk_by_edit(
    targets: &[PathBuf],
    cwd: &Path,
    flash_home: &Path,
) -> Option<AtRisk> {
    let mut risk = AtRisk::load(flash_home)?;
    if targets.is_empty() {
        let dir = real_path(cwd);
        if risk.misses(&dir) {
            risk.run_in(dir);
        } else {
            risk.note_outside(&dir, false);
        }
    }
    // A new file has nothing to lose.
    for target in targets {
        if target.symlink_metadata().is_err() {
            continue;
        }
        if risk.misses(target) {
            risk.name(target.clone());
        } else {
            risk.note_outside(target, true);
        }
    }
    risk.found_any()
}

/// The existing files and folders the line names for something that may change
/// them.
fn note_named(risk: &mut AtRisk, found: &Found) {
    let words: Vec<(&Path, &str)> = found
        .mentions
        .changed()
        .filter(|(_, word)| !is_search_list(word) && !is_bracket(word))
        .collect();
    for (cwd, word) in words {
        for path in parse::paths_in(word) {
            for (real, whole) in on_disk(risk, cwd, path) {
                // Prose in a here-document often holds a lone `~` or `/`.
                if found.mentions.opaque && (real == risk.user || real == Path::new("/")) {
                    continue;
                }
                if !risk.misses(&real) {
                    risk.note_outside(&real, whole);
                    continue;
                }
                if whole {
                    risk.name(real);
                } else {
                    risk.run_in(real);
                }
            }
        }
    }
}

/// `PATH=a:b` and its like say where to look, not what to change.
fn is_search_list(word: &str) -> bool {
    word.split_once('=')
        .is_some_and(|(name, value)| name.ends_with("PATH") && value.contains(':'))
}

/// `[` and `{` as words are shell syntax, not patterns.
fn is_bracket(word: &str) -> bool {
    matches!(word, "[" | "[[" | "]" | "]]" | "{" | "}")
}

/// Unsaved folders where a program that may write runs.
fn note_runs(risk: &mut AtRisk, found: &Found) {
    for run in &found.runs {
        let writes = !run.reads && (run.program != "=" || !run.outputs.is_empty());
        if !writes {
            continue;
        }
        if risk.misses(&run.cwd) {
            risk.run_in(run.cwd.clone());
        } else {
            risk.note_outside(&run.cwd, false);
        }
    }
}

/// What `path` names that is there now, as only that can be lost. Each comes
/// with whether all of it is meant: a folder known only as the place where
/// something unknown matches is not.
fn on_disk(risk: &AtRisk, cwd: &Path, path: &str) -> Vec<(PathBuf, bool)> {
    if path.is_empty() || path == "{}" {
        return Vec::new();
    }
    let Some(full) = parse::expand(cwd, path) else {
        return Vec::new();
    };
    let mut places = vec![PathBuf::new()];
    for part in full.components() {
        let name = part.as_os_str().to_string_lossy();
        let normal = matches!(part, Component::Normal(_));
        let variable = normal && name.contains('$');
        if variable {
            let found = stands_for_entries(risk, path, &name, &places)
                .then(|| matching(&places, &parse::wildcard(&name)));
            match found {
                Some(found) if !found.is_empty() => places = found,
                // It could be anything, so only say the folder is at risk.
                _ => {
                    return places
                        .iter()
                        .filter_map(|place| there(place, false))
                        .collect();
                }
            }
        } else if normal && name.contains(['*', '?', '[', '{']) {
            // Text with spaces is more likely code than a shell pattern.
            if name.contains(char::is_whitespace) {
                return Vec::new();
            }
            places = matching(&places, &parse::wildcard(&name));
        } else {
            for place in &mut places {
                place.push(part);
            }
        }
    }
    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    for place in places {
        // Removing or replacing a link changes the link, writing through it
        // changes what it leads to.
        if place.symlink_metadata().is_ok_and(|meta| meta.is_symlink())
            && let (Some(folder), Some(name)) = (place.parent(), place.file_name())
        {
            found.push((real_path(folder).join(name), true));
        }
        found.extend(there(&place, true));
    }
    found
}

/// Whether the variable in `name` can be read as a pattern over the entries of
/// `places`: the path spells the folder before it, so `$dir/x` does not count.
/// In a broad folder the name must narrow it down as well.
fn stands_for_entries(risk: &AtRisk, path: &str, name: &str, places: &[PathBuf]) -> bool {
    // `$` before anything else is no variable, as in a `/x$/d` pattern.
    let variable = name
        .split('$')
        .skip(1)
        .any(|rest| rest.starts_with(|ch: char| ch.is_ascii_alphanumeric() || "_{@*".contains(ch)));
    let spelled = ["$HOME/", "${HOME}/", "$PWD/", "${PWD}/"]
        .iter()
        .any(|start| path.starts_with(start))
        || !path.starts_with('$') && path.split('$').next().is_some_and(|s| s.contains('/'));
    let bare = parse::wildcard(name) == "*";
    // Both as spelled and as resolved: the home folder is known by where it
    // leads, and a shared folder such as `/bin` may be a link elsewhere.
    let broad = |place: &PathBuf| risk.broad(place) || risk.broad(&real_path(place));
    variable && spelled && !(bare && places.iter().any(broad))
}

fn there(path: &Path, whole: bool) -> Option<(PathBuf, bool)> {
    let real = real_path(path);
    real.symlink_metadata().ok()?;
    Some((real, whole))
}

/// The entries of `places` that `pattern` matches.
fn matching(places: &[PathBuf], pattern: &str) -> Vec<PathBuf> {
    places
        .iter()
        .flat_map(|place| std::fs::read_dir(place).into_iter().flatten().flatten())
        .filter(|entry| parse::matches(pattern, &entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        // One more than a call copies, so that leaving some out is said.
        .take(MOST_MATCHES + 1)
        .collect()
}
