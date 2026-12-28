//! The save before a shell line or a file edit that may change files.
//!
//! The Git guard covers Git. This covers everything else: `rm`, redirects,
//! build tools, scripts, edit tools and whatever cannot be read from the line.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use super::{HookGuard, parse};
use crate::guard::hint::VaultMissing;
use crate::guard::run::auto_enroll;
use crate::{enrolled, events, external_git, progress_line, project, trust};

/// Starts the label of a snapshot taken before a line of this kind. `flash
/// undo` steps over one whose command changed nothing.
pub(crate) const AGENT_PREFIX: &str = "agent: ";

const LABEL_CHARS: usize = 200;

impl HookGuard {
    /// Save every project `line` may change, unless the line only reads or the
    /// Git guard has just saved it. Returns the projects that were not saved
    /// because protection is off.
    pub(crate) fn save_before(&mut self, line: &str, cwd: &Path) -> Result<Vec<PathBuf>> {
        if parse::is_read_only(line) {
            return Ok(Vec::new());
        }
        self.save_dirs(&line_dirs(&parse::scan(line, cwd))?, line)
    }

    /// Save the projects a script run by `line` may change from `cwd`.
    pub(crate) fn save_before_script(
        &mut self,
        line: &str,
        body: &str,
        cwd: &Path,
    ) -> Result<Vec<PathBuf>> {
        if parse::is_read_only(body) {
            return Ok(Vec::new());
        }
        self.save_dirs(&line_dirs(&parse::scan(body, cwd))?, line)
    }

    /// The same for `body` run somewhere the Git guard does not look: Git
    /// commands that change something count too. `line` is the call's own.
    pub(crate) fn save_elsewhere(
        &mut self,
        line: &str,
        body: &str,
        cwd: &Path,
    ) -> Result<Vec<PathBuf>> {
        if !parse::may_change(body) {
            return Ok(Vec::new());
        }
        self.save_dirs(&line_dirs(&parse::scan(body, cwd))?, line)
    }

    /// Save every project an edit of `targets` may change. A tool call that
    /// names no file saves the project it runs in.
    pub(crate) fn save_before_edit(
        &mut self,
        targets: &[PathBuf],
        cwd: &Path,
        line: &str,
    ) -> Result<Vec<PathBuf>> {
        // The folder of a new file may not exist yet.
        let mut dirs: Vec<PathBuf> = targets
            .iter()
            .filter_map(|target| target.ancestors().skip(1).find(|dir| dir.is_dir()))
            .map(Path::to_path_buf)
            .collect();
        if targets.is_empty() {
            dirs.push(cwd.to_path_buf());
        }
        self.save_dirs(&dirs, line)
    }

    fn save_dirs(&mut self, dirs: &[PathBuf], line: &str) -> Result<Vec<PathBuf>> {
        let mut off = Vec::new();
        if dirs.is_empty() {
            return Ok(off);
        }
        let home = trust::trusted_home()?.path;
        for dir in dirs {
            let Some(root) = project_of(&home, dir)? else {
                continue;
            };
            let vault_path = project::vault_path(&home, &root)?;
            if self.saved(&home, &vault_path) {
                continue;
            }
            if !vault_path.is_dir() {
                // A record without a vault means the history was deleted.
                if enrolled::exists(&home, &root)? {
                    return Err(VaultMissing {
                        root,
                        vault: vault_path,
                    }
                    .into());
                }
                if !may_enrol(&home, &root) {
                    continue;
                }
            }
            if project::is_disabled(&vault_path) {
                // Recorded first, and required: see the Git guard for why.
                events::record(&home, events::UNPROTECTED_RUN, Some(&root), &label(line))
                    .context("protection is OFF and this command could not be recorded")?;
                off.push(root.clone());
            } else {
                save(&home, &root, &vault_path, label(line))?;
            }
            self.seen.insert(root);
        }
        Ok(off)
    }
}

/// Every folder whose project the line may change: where its commands run,
/// what they name, and the known projects under a folder they name.
fn line_dirs(found: &parse::Found) -> Result<Vec<PathBuf>> {
    let mut dirs = found.dirs.clone();
    let reached = parse::reached(&found.mentions);
    let mut known = Vec::new();
    if reached.iter().any(|reach| !reach.under.is_empty()) {
        let home = trust::trusted_home()?.path;
        known = project::enrolled_projects_report(&home)?.projects;
    }
    for reach in reached {
        dirs.extend(
            known
                .iter()
                .filter_map(|project| project.workspace.canonicalize().ok())
                .filter(|root| reaches(&reach, root)),
        );
        dirs.push(reach.dir);
    }
    Ok(dirs)
}

/// Whether `root` is inside an entry of the reached folder.
fn reaches(reach: &parse::Reach, root: &Path) -> bool {
    let entry = root
        .strip_prefix(&reach.dir)
        .ok()
        .and_then(|rest| rest.components().next());
    entry.is_some_and(|entry| {
        let name = entry.as_os_str().to_string_lossy();
        reach
            .under
            .iter()
            .any(|pattern| parse::matches(pattern, &name))
    })
}

/// The project `dir` belongs to, if any.
fn project_of(home: &Path, dir: &Path) -> Result<Option<PathBuf>> {
    match project::find_workspace_from_vault(home, dir) {
        Ok(root) => Ok(Some(root)),
        // Inside a repository this is a real failure, not "no project here".
        Err(error) if project::find_workspace(dir).is_ok() => Err(error),
        Err(_) => Ok(None),
    }
}

/// Whether the hook may start protecting `root`, by the same rules as at an
/// agent's first command.
fn may_enrol(home: &Path, root: &Path) -> bool {
    trust::setup_complete(home)
        && root != Path::new("/")
        && project::home_dir().is_ok_and(|user| user != root)
        && external_git::warning_for(home, root).is_none()
}

fn save(home: &Path, root: &Path, vault_path: &Path, label: String) -> Result<()> {
    let vault = if vault_path.is_dir() {
        let _ = enrolled::ensure(home, root);
        Vault::open(vault_path)?
    } else {
        let vault = auto_enroll(home, root, vault_path)?;
        enrolled::refresh(home, root)?;
        events::record_best_effort(home, "auto-enroll", Some(root), "agent hook");
        vault
    };
    progress_line::watch("saving a snapshot before this command", || {
        checkpoint(&vault, root, SnapshotKind::Guard, Some(label))
    })
    .context("checkpoint failed; the command was not run")?;
    Ok(())
}

/// One line, so that `flash log` stays one line per snapshot.
pub(crate) fn label(line: &str) -> String {
    let flat = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut label = format!("{AGENT_PREFIX}{flat}");
    if let Some((end, _)) = label.char_indices().nth(LABEL_CHARS) {
        label.truncate(end);
        label.push('…');
    }
    label
}
