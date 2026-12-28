//! Paired checkpoints for guarded Git commands run inside a linked worktree.
//!
//! A linked worktree keeps its files in its own directory and its Git state
//! somewhere else: `HEAD`, the index and rebase state in the common
//! repository's `worktrees/<name>/`, and branches, tags and objects shared
//! with every other checkout. One vault covers one workspace, so a guarded
//! command there is covered by two snapshots, one in each vault, kept together
//! by a *pair record*:
//!
//! - the worktree's vault holds a `Guard` snapshot of the worktree's files,
//!   labelled with [`PAIRED_SUFFIX`];
//! - the main repository's vault holds a partner snapshot (kind `Manual`, so
//!   the main repository's own `flash undo` never takes it for its guard
//!   snapshot) whose `.git/worktrees/<name>` is the worktree's `HEAD` and
//!   index from before the command;
//! - `<worktree vault>/pairs/<worktree snapshot id>` names the partner and
//!   holds the values of `refs/heads/*` before and after the command.
//!
//! Branches are not restored from the partner snapshot: a restore of shared
//! refs would also undo what other checkouts did since. Instead the recorded
//! before and after values are applied with Git's own compare-and-swap, so a
//! ref that moved after the command is reported and left alone.
//!
//! Commands that can delete objects or other branches (`gc`, `prune`,
//! `reflog expire`, `update-ref`, `branch -D`, `stash`, ...) are not in
//! [`command_is_supported`] and stay blocked in a linked worktree.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use flash_engine::{ObjectId, ObjectKind, Vault};
use serde_json::{Map, Value, json};

use crate::guard::classify::{GitConfig, global_options};
use crate::guard::sanitize_git_probe;
use crate::identity;
use crate::project;

mod check;
mod scan;

pub use check::{add_to_report, partner_vault};

/// Directory inside a worktree vault holding its pair records.
pub const DIR: &str = "pairs";

/// Ends the label of a worktree guard snapshot that has a partner.
pub const PAIRED_SUFFIX: &str = " [paired]";

/// Starts the label of a partner snapshot in the main repository's vault.
pub const PARTNER_LABEL_PREFIX: &str = "pair partner: ";

const RECORD_VERSION: u64 = 1;

/// Shared branch heads: ref name to object id.
pub type RefMap = BTreeMap<String, String>;

/// Whether a snapshot label says the snapshot has a partner.
pub fn is_paired_label(label: Option<&str>) -> bool {
    label.is_some_and(|label| label.ends_with(PAIRED_SUFFIX))
}

/// The commands that may run in a linked worktree under a paired checkpoint.
///
/// An allowlist, so a command nobody thought about stays blocked. Everything
/// here changes the worktree's files, its `HEAD` and index, and at most the
/// branch the worktree has checked out (or a branch it creates). `stash` is
/// left out on purpose: `refs/stash` and its reflog are shared, and a
/// compare-and-swap of the ref cannot restore the reflog.
pub fn command_is_supported(resolved_args: &[OsString], config: &GitConfig) -> bool {
    unsupported_reason(resolved_args, config).is_none()
}

pub fn unsupported_reason(resolved_args: &[OsString], config: &GitConfig) -> Option<&'static str> {
    const SUPPORTED: &[&str] = &[
        "reset",
        "clean",
        "checkout",
        "switch",
        "restore",
        "rm",
        "rebase",
        "merge",
        "pull",
        "cherry-pick",
        "revert",
        "am",
        "apply",
        "commit",
    ];
    let index = global_options(resolved_args).len();
    let Some(command) = resolved_args.get(index).and_then(|arg| arg.to_str()) else {
        return Some("no Git subcommand was supplied");
    };
    if !SUPPORTED.contains(&command) {
        return Some("this Git command is outside the linked-worktree paired-operation allowlist");
    }
    let args = &resolved_args[index + 1..];

    if command == "apply" && apply_can_write_elsewhere(args) {
        return Some(
            "this `git apply` option can write outside this worktree, which the paired checkpoint does not cover",
        );
    }

    // A rebase with --update-refs deliberately moves other local branches too.
    // The pair record only reverts the branch checked out before/after this
    // command, so allowing it would leave sibling refs silently moved after undo.
    let update_refs = bool_option_override(args, "--update-refs")
        .unwrap_or_else(|| config.rebase_update_refs_enabled());
    if matches!(command, "rebase" | "pull") && update_refs {
        return Some(
            "this rebase can move local branches beyond the branch checked out in this worktree",
        );
    }

    // These commands can update submodule worktrees and their private Git
    // administration. The main-repository partner snapshot currently restores
    // only this outer worktree's admin directory, not nested submodule admin.
    // Refuse explicit recursive operation and the repository-wide default.
    let can_recurse = matches!(
        command,
        "reset" | "checkout" | "switch" | "restore" | "pull"
    );
    let recurse_submodules = bool_option_override(args, "--recurse-submodules")
        .unwrap_or_else(|| config.submodule_recurse_enabled());
    if can_recurse && recurse_submodules {
        return Some(
            "this command would recursively update submodule state that is not part of the paired checkpoint",
        );
    }

    None
}

/// `--unsafe-paths` lets a patch name files anywhere, and
/// `--build-fake-ancestor` writes a file at whatever path it is given. Every
/// argument is looked at, also after `--`, which another option can take as its
/// value.
fn apply_can_write_elsewhere(args: &[OsString]) -> bool {
    args.iter().any(|argument| {
        let bytes = argument.as_encoded_bytes();
        let name = bytes.split(|byte| *byte == b'=').next().unwrap_or(bytes);
        std::str::from_utf8(name).is_ok_and(|option| {
            option_matches(option, "--unsafe-paths")
                || option_matches(option, "--build-fake-ancestor")
        })
    })
}

fn bool_option_override(args: &[OsString], name: &str) -> Option<bool> {
    let negative_name = name.strip_prefix("--").map(|name| format!("--no-{name}"))?;
    let mut result = None;
    for argument in args {
        let Some(raw) = argument.to_str() else {
            continue;
        };
        if raw == "--" {
            break;
        }
        let (option, value) = raw
            .split_once('=')
            .map_or((raw, None), |(option, value)| (option, Some(value)));
        if option_matches(option, &negative_name) {
            result = Some(false);
        } else if option_matches(option, name) {
            let enabled = value.is_none_or(|value| {
                !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "no" | "false" | "off" | "0"
                )
            });
            result = Some(enabled);
        }
    }
    result
}

fn option_matches(option: &str, full_name: &str) -> bool {
    option == full_name
        || (option.starts_with("--") && option.len() > 2 && full_name.starts_with(option))
}

/// What one guarded command in a linked worktree was paired with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairRecord {
    /// The worktree vault's guard snapshot this record belongs to.
    pub worktree_snapshot: ObjectId,
    /// The main repository's snapshot taken just before it.
    pub partner_snapshot: ObjectId,
    /// The main repository's workspace; its vault is derived from this.
    pub partner_workspace: PathBuf,
    /// The worktree's directory name under `<common>/worktrees/`.
    pub admin_name: String,
    /// The Git command, as the guard saw it.
    pub command: String,
    pub time_ms: u64,
    /// `refs/heads/*` before the command.
    pub refs_before: RefMap,
    /// `refs/heads/*` after the command. `None` until the command has
    /// finished and the guard could record it; undo cannot tell what the
    /// command did to shared refs without it.
    pub refs_after: Option<RefMap>,
    /// The branches this command can have changed: the ones `HEAD` of this
    /// worktree pointed at before it and after it. A branch outside this set
    /// that moved during the command was moved by something else (another
    /// worktree, the main repository) and is not this command's to undo.
    /// `None` for a record written before this field existed: unscoped.
    pub scope: Option<Vec<String>>,
}

impl PairRecord {
    /// The path, inside the main repository's workspace, of the worktree's
    /// private Git directory.
    pub fn admin_path(&self) -> PathBuf {
        Path::new(".git").join("worktrees").join(&self.admin_name)
    }

    fn to_bytes(&self, home: &Path) -> Result<Vec<u8>> {
        let partner_workspace = self.partner_workspace.to_str().context(
            "the main repository's path is not valid UTF-8, so a pair cannot be recorded",
        )?;
        let mut object = Map::new();
        object.insert("version".into(), json!(RECORD_VERSION));
        object.insert(
            "worktree_snapshot".into(),
            json!(self.worktree_snapshot.to_hex()),
        );
        object.insert(
            "partner_snapshot".into(),
            json!(self.partner_snapshot.to_hex()),
        );
        object.insert("partner_workspace".into(), json!(partner_workspace));
        object.insert(
            "partner_project".into(),
            json!(project::project_id(home, &self.partner_workspace)?.to_hex()),
        );
        object.insert("admin_name".into(), json!(self.admin_name));
        object.insert("command".into(), json!(self.command));
        object.insert("time_ms".into(), json!(self.time_ms));
        object.insert("refs_before".into(), json!(self.refs_before));
        object.insert("refs_after".into(), json!(self.refs_after));
        object.insert("scope".into(), json!(self.scope));
        let mut bytes = serde_json::to_vec_pretty(&Value::Object(object))?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let value: Value = serde_json::from_slice(bytes).context("pair record is not JSON")?;
        let object = value.as_object().context("pair record is not an object")?;
        let version = object.get("version").and_then(Value::as_u64);
        if version != Some(RECORD_VERSION) {
            bail!("pair record has an unsupported version {version:?}");
        }
        let text = |name: &str| -> Result<&str> {
            object
                .get(name)
                .and_then(Value::as_str)
                .with_context(|| format!("pair record has no `{name}`"))
        };
        let id = |name: &str| -> Result<ObjectId> {
            ObjectId::from_hex(text(name)?)
                .map_err(|_| anyhow::anyhow!("pair record `{name}` is not a snapshot id"))
        };
        let refs = |value: &Value| -> Result<RefMap> {
            let map = value
                .as_object()
                .context("pair record refs are not an object")?;
            map.iter()
                .map(|(name, oid)| {
                    oid.as_str()
                        .map(|oid| (name.clone(), oid.to_string()))
                        .context("pair record ref value is not text")
                })
                .collect()
        };
        let refs_after = match object.get("refs_after") {
            None | Some(Value::Null) => None,
            Some(value) => Some(refs(value)?),
        };
        let scope = match object.get("scope") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_array()
                    .context("pair record scope is not a list")?
                    .iter()
                    .map(|name| {
                        name.as_str()
                            .map(str::to_string)
                            .context("pair record scope entry is not text")
                    })
                    .collect::<Result<Vec<_>>>()?,
            ),
        };
        Ok(Self {
            worktree_snapshot: id("worktree_snapshot")?,
            partner_snapshot: id("partner_snapshot")?,
            partner_workspace: PathBuf::from(text("partner_workspace")?),
            admin_name: text("admin_name")?.to_string(),
            command: text("command")?.to_string(),
            time_ms: object
                .get("time_ms")
                .and_then(Value::as_u64)
                .context("pair record has no `time_ms`")?,
            refs_before: refs(
                object
                    .get("refs_before")
                    .context("pair record has no refs_before")?,
            )?,
            refs_after,
            scope,
        })
    }

    /// Id of the partner's project, for matching a vault directory name.
    fn partner_project_hex(bytes: &[u8]) -> Option<String> {
        let value: Value = serde_json::from_slice(bytes).ok()?;
        value.get("partner_project")?.as_str().map(str::to_string)
    }
}

fn record_path(vault_root: &Path, snapshot: ObjectId) -> PathBuf {
    vault_root.join(DIR).join(snapshot.to_hex())
}

/// Save a record, replacing an older one. Durable before it returns.
pub fn write(vault_root: &Path, record: &PairRecord) -> Result<()> {
    // A vault is `<home>/projects/<id>`.
    let home = vault_root
        .ancestors()
        .nth(2)
        .context("vault is not inside a Flash home")?;
    project::write_private_atomic(
        &record_path(vault_root, record.worktree_snapshot),
        &record.to_bytes(home)?,
    )
}

/// The record for a worktree snapshot: `None` when there is none, an error
/// when it exists but cannot be read (the caller must not treat that as
/// "unpaired").
pub fn read(vault_root: &Path, snapshot: ObjectId) -> Result<Option<PairRecord>> {
    let path = record_path(vault_root, snapshot);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let mut record = PairRecord::from_bytes(&bytes)
        .with_context(|| format!("read pair record {}", path.display()))?;
    // The main repository may have been renamed since. Its vault knows where.
    let project = PairRecord::partner_project_hex(&bytes);
    if let (Some(home), Some(project)) = (vault_root.ancestors().nth(2), project)
        && let Some(current) = identity::current_path(home, &home.join("projects").join(project))?
    {
        record.partner_workspace = current;
    }
    Ok(Some(record))
}

/// Record what the command did to shared refs, and the branch `HEAD` of the
/// worktree points at now (it may be one the command created or switched to).
pub fn finish(
    vault_root: &Path,
    snapshot: ObjectId,
    after: RefMap,
    head_after: Option<String>,
) -> Result<()> {
    let mut record =
        read(vault_root, snapshot)?.context("pair record vanished before it was finished")?;
    record.refs_after = Some(after);
    let new_head = head_after.filter(|head| {
        record
            .scope
            .as_ref()
            .is_some_and(|scope| !scope.contains(head))
    });
    if let (Some(scope), Some(head)) = (record.scope.as_mut(), new_head) {
        scope.push(head);
    }
    write(vault_root, &record)
}

/// Delete records whose worktree snapshot no longer exists in its vault.
/// Returns how many were removed. A record that cannot be read is kept: it
/// may still be the only thing naming a partner snapshot.
pub fn prune_records(vault_root: &Path) -> Result<usize> {
    let dir = vault_root.join(DIR);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error).with_context(|| format!("read {}", dir.display())),
    };
    let vault = Vault::open(vault_root)?;
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| ObjectId::from_hex(name).ok())
        else {
            continue;
        };
        if !vault.object_path(ObjectKind::Snapshot, id).exists() {
            fs::remove_file(entry.path())
                .with_context(|| format!("remove {}", entry.path().display()))?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Partner snapshots, in the vault at `partner_vault_root`, that pair records
/// in any vault of `home` still name. Garbage collection of that vault must
/// keep them.
///
/// A record whose worktree snapshot is gone no longer needs its partner and
/// is skipped. A record that cannot be read is an error: guessing would risk
/// collecting a snapshot an undo needs. (`flash doctor` finds such records
/// with the same scan.)
pub fn partner_snapshots_for(home: &Path, partner_vault_root: &Path) -> Result<Vec<ObjectId>> {
    let Some(partner_name) = partner_vault_root
        .file_name()
        .and_then(|name| name.to_str())
    else {
        return Ok(Vec::new());
    };
    let mut partners = Vec::new();
    let mut vaults = scan::OpenVaults::default();
    for found in scan::scan(home, Some(partner_vault_root))? {
        let parsed = found.parsed?;
        if parsed.partner_project.as_deref() != Some(partner_name) {
            continue;
        }
        let record = parsed.record;
        let gone = vaults.snapshot_is_gone(&found.vault_root, record.worktree_snapshot);
        if !gone && !partners.contains(&record.partner_snapshot) {
            partners.push(record.partner_snapshot);
        }
    }
    Ok(partners)
}

/// `refs/heads/*` as Git sees it from the directory the guard runs in.
pub fn snapshot_refs(real_git: &Path, globals: &[OsString]) -> Result<RefMap> {
    flash_engine::perf::add("subprocess.git", 1);
    let mut command = Command::new(real_git);
    sanitize_git_probe(&mut command);
    let output = command
        .args(globals)
        .args([
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/heads/",
        ])
        .output()
        .with_context(|| format!("run Git at {}", real_git.display()))?;
    if !output.status.success() {
        bail!(
            "could not read branch heads: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let text = String::from_utf8(output.stdout).context("branch heads are not valid UTF-8")?;
    let mut refs = RefMap::new();
    for line in text.lines() {
        let (oid, name) = line
            .split_once(' ')
            .with_context(|| format!("unexpected for-each-ref line {line:?}"))?;
        refs.insert(name.to_string(), oid.to_string());
    }
    Ok(refs)
}

/// The branch `HEAD` points at, as Git sees it from the directory the guard
/// runs in: `None` when `HEAD` is detached (or not on a local branch).
pub fn snapshot_head_branch(real_git: &Path, globals: &[OsString]) -> Result<Option<String>> {
    flash_engine::perf::add("subprocess.git", 1);
    let mut command = Command::new(real_git);
    sanitize_git_probe(&mut command);
    let output = command
        .args(globals)
        .args(["symbolic-ref", "-q", "HEAD"])
        .output()
        .with_context(|| format!("run Git at {}", real_git.display()))?;
    match output.status.code() {
        // `-q` makes a detached HEAD exit 1 with no message.
        Some(1) if output.stderr.is_empty() => Ok(None),
        Some(0) => {
            let text = String::from_utf8(output.stdout).context("HEAD is not valid UTF-8")?;
            let name = text.trim_end_matches('\n');
            Ok(name.starts_with("refs/heads/").then(|| name.to_string()))
        }
        _ => bail!(
            "could not read which branch HEAD is on: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

/// One ref to put back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefRevert {
    /// The command moved it; move it back (only if it is still where the
    /// command left it).
    Move {
        name: String,
        from: String,
        to: String,
    },
    /// The command created it; delete it (only if it is still there).
    Delete { name: String, from: String },
    /// The command deleted it; create it again (only if it is still absent).
    Create { name: String, to: String },
}

impl RefRevert {
    pub fn name(&self) -> &str {
        match self {
            Self::Move { name, .. } | Self::Delete { name, .. } | Self::Create { name, .. } => name,
        }
    }

    /// `refs/heads/x: abc1234 -> def5678`
    pub fn describe(&self) -> String {
        let short = |oid: &str| oid.chars().take(9).collect::<String>();
        match self {
            Self::Move { name, from, to } => format!("{name}: {} -> {}", short(from), short(to)),
            Self::Delete { name, from } => format!("{name}: {} -> (deleted)", short(from)),
            Self::Create { name, to } => format!("{name}: (absent) -> {}", short(to)),
        }
    }
}

/// What undoing the recorded ref changes involves right now.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RefPlan {
    /// Refs the command changed and that are still where it left them.
    pub reverts: Vec<RefRevert>,
    /// Refs the command changed that have moved since: `(name, expected, found)`.
    pub moved: Vec<(String, Option<String>, Option<String>)>,
}

/// Work out which of the command's ref changes can still be reversed.
///
/// With a `scope`, only those branches are considered the command's: a change
/// to any other branch between `before` and `after` was somebody else's.
pub fn plan_ref_reverts(
    before: &RefMap,
    after: &RefMap,
    current: &RefMap,
    scope: Option<&[String]>,
) -> RefPlan {
    let mut plan = RefPlan::default();
    let names: std::collections::BTreeSet<&String> = before
        .keys()
        .chain(after.keys())
        .filter(|name| scope.is_none_or(|scope| scope.contains(*name)))
        .collect();
    for name in names {
        let (was, left) = (before.get(name), after.get(name));
        if was == left {
            continue;
        }
        let now = current.get(name);
        if now != left {
            plan.moved.push((name.clone(), left.cloned(), now.cloned()));
            continue;
        }
        plan.reverts.push(match (was, left) {
            (Some(to), Some(from)) => RefRevert::Move {
                name: name.clone(),
                from: from.clone(),
                to: to.clone(),
            },
            (None, Some(from)) => RefRevert::Delete {
                name: name.clone(),
                from: from.clone(),
            },
            (Some(to), None) => RefRevert::Create {
                name: name.clone(),
                to: to.clone(),
            },
            (None, None) => continue,
        });
    }
    plan
}

/// Apply the reverts as one Git transaction: all of them or none.
pub fn apply_ref_reverts(
    real_git: &Path,
    globals: &[OsString],
    reverts: &[RefRevert],
) -> Result<()> {
    if reverts.is_empty() {
        return Ok(());
    }
    let mut script = String::new();
    for revert in reverts {
        match revert {
            RefRevert::Move { name, from, to } => {
                script.push_str(&format!("update {name} {to} {from}\n"));
            }
            RefRevert::Delete { name, from } => script.push_str(&format!("delete {name} {from}\n")),
            RefRevert::Create { name, to } => script.push_str(&format!("create {name} {to}\n")),
        }
    }
    flash_engine::perf::add("subprocess.git", 1);
    let mut command = Command::new(real_git);
    sanitize_git_probe(&mut command);
    let mut child = command
        .args(globals)
        .args(["update-ref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("run Git at {}", real_git.display()))?;
    child
        .stdin
        .take()
        .context("open Git's input")?
        .write_all(script.as_bytes())
        .context("send ref updates to Git")?;
    let output = child.wait_with_output().context("wait for Git")?;
    if !output.status.success() {
        bail!(
            "Git refused the ref updates, so no branch was changed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "pair_tests.rs"]
mod tests;
