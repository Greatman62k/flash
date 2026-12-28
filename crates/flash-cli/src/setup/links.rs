//! The links setup installs, checked together before anything is changed, so
//! that a moved binary takes one cleanup and not one per link.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::{SetupPaths, resolve_link_target, shell_quote_path};

/// A link that points somewhere other than it should.
pub(crate) struct Stale {
    pub(crate) link: PathBuf,
    pub(crate) target: PathBuf,
}

/// The paths a command cannot take over: links elsewhere, and everything else.
#[derive(Default)]
pub(crate) struct Taken {
    pub(crate) stale: Vec<Stale>,
    pub(crate) not_links: Vec<PathBuf>,
}

/// Every path setup puts a link at, under the Flash home.
pub(crate) fn paths_in(flash_home: &Path) -> [PathBuf; 3] {
    ["bin/git", "run-bin/rm", "run-bin/mv"].map(|name| flash_home.join(name))
}

/// Look at all of them. `ours` says whether a link may be replaced or removed.
pub(crate) fn taken(
    flash_home: &Path,
    ours: impl Fn(&Path, &Path) -> Result<bool>,
) -> Result<Taken> {
    let mut taken = Taken::default();
    for link in paths_in(flash_home) {
        match fs::symlink_metadata(&link) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let target = fs::read_link(&link)
                    .with_context(|| format!("read wrapper {}", link.display()))?;
                if !ours(&link, &target)? {
                    taken.stale.push(Stale { link, target });
                }
            }
            Ok(_) => taken.not_links.push(link),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("stat {}", link.display())),
        }
    }
    Ok(taken)
}

/// Refuse, naming every path at once, if any link setup needs is taken.
pub(crate) fn check(paths: &SetupPaths, system_bin_dir: &Path) -> Result<()> {
    let exe = &paths.current_exe;
    let taken = taken(&paths.flash_home, |_, target| Ok(target == exe.as_path()))?;
    if taken.is_empty() {
        return Ok(());
    }
    let system = old_system_wrapper(system_bin_dir, &taken.stale);
    let mut lines = vec!["setup changed nothing: paths it needs are already taken".to_string()];
    let heading = format!("Links to something other than {}:", exe.display());
    lines.extend(taken.describe(&heading, "flash setup"));
    if let Some(old) = system {
        lines.extend(system_advice(exe, &old));
    }
    bail!(lines.join("\n"));
}

/// The system-wide wrapper, when it was left at the same old Flash binary.
/// `flash setup` does not install it, but the same move breaks it.
fn old_system_wrapper(system_bin_dir: &Path, stale: &[Stale]) -> Option<Stale> {
    let link = system_bin_dir.join("git");
    let target = resolve_link_target(&link, fs::read_link(&link).ok()?);
    let left_behind = target.file_name().is_some_and(|name| name == "flash")
        && stale.iter().any(|old| old.target == target);
    left_behind.then_some(Stale { link, target })
}

impl Taken {
    pub(crate) fn is_empty(&self) -> bool {
        self.stale.is_empty() && self.not_links.is_empty()
    }

    /// The paths, how to clear them, and the command to run again.
    pub(crate) fn describe(&self, heading: &str, again: &str) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.stale.is_empty() {
            lines.push(heading.to_string());
            lines.extend(self.stale.iter().map(entry));
            lines.push("Remove them all with:".to_string());
            lines.push(removal(self.stale.iter().map(|old| old.link.as_path())));
        }
        if !self.not_links.is_empty() {
            lines.push("Not links, so look at each one and move it aside yourself:".to_string());
            let paths = self.not_links.iter();
            lines.extend(paths.map(|path| format!("  {}", path.display())));
        }
        lines.push(format!("Then run `{again}` again."));
        lines
    }
}

fn entry(old: &Stale) -> String {
    format!("  {} -> {}", old.link.display(), old.target.display())
}

fn system_advice(exe: &Path, old: &Stale) -> [String; 5] {
    [
        "The system-wide Git wrapper was left behind too:".to_string(),
        entry(old),
        "To replace it:".to_string(),
        format!("  sudo rm -- {}", quoted(&old.link)),
        format!("  sudo {} setup --system", quoted(exe)),
    ]
}

/// One `rm` line for links only: removing a link leaves its target alone.
fn removal<'a>(links: impl Iterator<Item = &'a Path>) -> String {
    let links = links.map(quoted).collect::<Vec<_>>();
    format!("  rm -- {}", links.join(" "))
}

fn quoted(path: &Path) -> String {
    shell_quote_path(path).unwrap_or_else(|_| path.display().to_string())
}
