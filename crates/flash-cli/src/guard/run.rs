//! Git guard execution.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::guard::classify::{
    Classification, CommandSet, Decision, GitConfig, Resolution, classify_resolved,
    effective_working_dir, global_options, resolve_invocation, worktree_remove_target_resolved,
};
use crate::guard::locks::wait_for_git_locks;
use crate::project;

/// Run the Git guard role and return a process exit code.
pub fn run(args: Vec<OsString>) -> u8 {
    let git_args = match args.get(1..) {
        Some(args) => args,
        None => &[],
    };
    match run_guard(git_args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("flash: BLOCKED {}", command_text(git_args));
            eprintln!("  reason: {error}");
            eprintln!("  next:   {}", block_hint(&error));
            1
        }
    }
}

fn run_guard(git_args: &[OsString]) -> Result<u8> {
    let home = project::flash_home()?;
    let real_git = read_real_git(&home)?;
    let (config, resolution, commands) = resolve_with_config(&real_git, git_args)?;
    let classification = match &resolution {
        Resolution::Resolved(resolved) => classify_resolved(resolved, &config, &commands),
        Resolution::ShellAlias => Classification::guard("shell alias"),
        Resolution::AliasLimit => Classification::guard("alias resolution limit"),
        Resolution::BadAlias => Classification::guard("unparseable alias"),
        Resolution::EmptyAlias => Classification::allow("empty alias"),
    };
    if classification.decision == Decision::Allow {
        return exec_real_git(&real_git, git_args);
    }

    let resolved_args = match &resolution {
        Resolution::Resolved(resolved) => resolved.clone(),
        _ => git_args.to_vec(),
    };
    let globals = global_options(&resolved_args);
    let Some(root) = find_project_root(&real_git, &globals)? else {
        bail!("not inside a Git repository; run this command inside a repository");
    };
    let vault_path = project::vault_path(&home, &root)?;

    if !matches!(resolution, Resolution::Resolved(_)) {
        let error = anyhow::anyhow!(
            "alias cannot be resolved safely; run the real Git binary or `flash off` to run it"
        );
        return allow_once_or_block(&vault_path, &real_git, git_args, error);
    }

    match guarded_steps(
        &home,
        &real_git,
        &globals,
        &resolved_args,
        &root,
        &vault_path,
        git_args,
    ) {
        Ok(()) => exec_real_git(&real_git, git_args),
        Err(error) => allow_once_or_block(&vault_path, &real_git, git_args, error),
    }
}

fn resolve_with_config(
    real_git: &Path,
    git_args: &[OsString],
) -> Result<(GitConfig, Resolution, CommandSet)> {
    let mut globals = global_options(git_args);
    let mut config = GitConfig::load(real_git, &globals)?;
    // Without aliases the command set cannot change resolution, so avoid an
    // extra Git process for the common case.
    let commands = if config.aliases().is_empty() {
        CommandSet::static_set()
    } else {
        CommandSet::load(real_git)
    };
    for _ in 0..3 {
        let aliases = config.aliases();
        let resolution = resolve_invocation(git_args, &aliases, &commands);
        match &resolution {
            Resolution::Resolved(resolved) => {
                let effective = global_options(resolved);
                if effective == globals {
                    return Ok((config, resolution, commands));
                }
                globals = effective;
                config = GitConfig::load(real_git, &globals)?;
            }
            _ => return Ok((config, resolution, commands)),
        }
    }
    let aliases = config.aliases();
    let resolution = resolve_invocation(git_args, &aliases, &commands);
    if matches!(resolution, Resolution::Resolved(_)) {
        return Ok((config, Resolution::AliasLimit, commands));
    }
    Ok((config, resolution, commands))
}

fn guarded_steps(
    home: &Path,
    real_git: &Path,
    globals: &[OsString],
    resolved_args: &[OsString],
    root: &Path,
    vault_path: &Path,
    git_args: &[OsString],
) -> Result<()> {
    let target = worktree_remove_target_resolved(resolved_args);
    if project::is_disabled(vault_path) {
        if let Some(target) = target {
            checkpoint_worktree_target(home, globals, &target)?;
        }
        return Ok(());
    }
    let git_dir = git_dir_inside_project(real_git, globals, root)?;
    wait_for_git_locks(&git_dir)?;
    if let Some(target) = target {
        checkpoint_worktree_target(home, globals, &target)?;
    }
    let vault = if vault_path.is_dir() {
        Vault::open(vault_path).with_context(|| {
            format!(
                "project {} is not protected; run `flash on` there",
                root.display()
            )
        })?
    } else {
        auto_enroll(home, root, vault_path)?
    };
    let label = Some(format!("guard: {}", command_text(git_args)));
    checkpoint(&vault, root, SnapshotKind::Guard, label)
        .context("checkpoint failed; Git was not run")?;
    Ok(())
}

fn allow_once_or_block(
    vault_path: &Path,
    real_git: &Path,
    git_args: &[OsString],
    error: anyhow::Error,
) -> Result<u8> {
    if vault_path.is_dir() && project::take_allow_once(vault_path)? {
        eprintln!(
            "flash: allowing one guarded command without a checkpoint: {}",
            command_text(git_args)
        );
        return exec_real_git(real_git, git_args);
    }
    Err(error)
}

fn checkpoint_worktree_target(home: &Path, globals: &[OsString], target: &OsStr) -> Result<()> {
    let cwd = effective_working_dir(globals).map_err(anyhow::Error::msg)?;
    let target_path = Path::new(target);
    let target_path = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        cwd.join(target_path)
    };
    let target_root = fs::canonicalize(&target_path)
        .with_context(|| format!("resolve worktree target {}", target_path.display()))?;
    if !target_root.is_dir() {
        bail!(
            "worktree target {} is not a directory; cannot checkpoint it before removal",
            target_root.display()
        );
    }
    let vault_path = project::vault_path(home, &target_root)?;
    if !vault_path.is_dir() {
        bail!(
            "worktree target {} is not protected; run `flash on` there before removing it",
            target_root.display()
        );
    }
    if project::is_disabled(&vault_path) {
        bail!(
            "protection is off for worktree target {}; run `flash on` there before removing it",
            target_root.display()
        );
    }
    let vault = Vault::open(&vault_path)
        .with_context(|| format!("open vault for worktree target {}", target_root.display()))?;
    checkpoint(
        &vault,
        &target_root,
        SnapshotKind::Guard,
        Some(format!("guard: worktree remove {}", target_root.display())),
    )
    .context("checkpoint target worktree failed; Git was not run")?;
    Ok(())
}

fn auto_enroll(home: &Path, root: &Path, vault_path: &Path) -> Result<Vault> {
    let user_home = project::home_dir()?;
    if root == user_home || root == Path::new("/") {
        bail!("refusing to auto-enroll home or root; run `flash on` inside a project");
    }
    let available = project::available_bytes(home)?;
    if available < project::FREE_SPACE_FLOOR {
        bail!("not enough free space to protect this project; free at least 2 GiB and retry");
    }
    let vault = Vault::create(vault_path).context("auto-enroll vault")?;
    project::write_workspace(vault_path, root)?;
    Ok(vault)
}

fn read_real_git(home: &Path) -> Result<PathBuf> {
    let path = home.join("real-git");
    let bytes = fs::read(&path)
        .with_context(|| format!("read real Git path {}; run `flash setup`", path.display()))?;
    let bytes = trim_line_ending(&bytes);
    if bytes.is_empty() {
        bail!(
            "real Git path {} is empty; run `flash setup`",
            path.display()
        );
    }
    let real_git = path_from_bytes(bytes)
        .with_context(|| format!("decode real Git path {}", path.display()))?;
    if !real_git.is_absolute() {
        bail!(
            "saved real Git path {} is not absolute; run `flash setup`",
            real_git.display()
        );
    }
    if real_git.starts_with(home.join("bin")) {
        bail!(
            "saved real Git path {} is inside the Flash wrapper directory; run `flash setup`",
            real_git.display()
        );
    }
    if let Ok(canonical) = fs::canonicalize(&real_git)
        && canonical.file_stem().is_some_and(|name| name == "flash")
    {
        bail!(
            "saved real Git path {} points at the Flash wrapper; run `flash setup`",
            real_git.display()
        );
    }
    Ok(real_git)
}

fn find_project_root(real_git: &Path, globals: &[OsString]) -> Result<Option<PathBuf>> {
    let output = Command::new(real_git)
        .args(globals)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .with_context(|| format!("run real Git at {}", real_git.display()))?;
    if !output.status.success() {
        return Ok(None);
    }
    let bytes = trim_line_ending(&output.stdout);
    if bytes.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        path_from_bytes(bytes).context("decode Git project root")?,
    ))
}

fn exec_real_git(real_git: &Path, args: &[OsString]) -> Result<u8> {
    let status = Command::new(real_git)
        .args(args)
        .status()
        .with_context(|| format!("run real Git at {}", real_git.display()))?;
    Ok(exit_code(status))
}

#[cfg(unix)]
fn exit_code(status: std::process::ExitStatus) -> u8 {
    use std::os::unix::process::ExitStatusExt;

    if let Some(code) = status.code() {
        return u8::try_from(code).unwrap_or(1);
    }
    status
        .signal()
        .and_then(|signal| u8::try_from(128 + signal).ok())
        .unwrap_or(1)
}

#[cfg(not(unix))]
fn exit_code(status: std::process::ExitStatus) -> u8 {
    status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or(1)
}

fn block_hint(error: &anyhow::Error) -> &'static str {
    if is_low_disk(error) {
        "free space, or run `flash allow-once`"
    } else if error
        .chain()
        .any(|cause| cause.to_string().contains("outside the project"))
    {
        "run inside the main repository; Flash does not guard linked worktrees"
    } else if is_workspace_changing(error) {
        "something is still writing to the project; pause the build, dev server or watcher and retry, or run `flash allow-once`"
    } else {
        "fix the problem and retry, or run `flash allow-once`"
    }
}

/// The checkpoint gave up because files kept changing while it was built.
fn is_workspace_changing(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<flash_engine::Error>(),
            Some(flash_engine::Error::WorkspaceChanged { .. })
        )
    })
}

fn is_low_disk(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<flash_engine::Error>(),
            Some(flash_engine::Error::LowDiskSpace { .. })
        )
    })
}

fn git_dir_inside_project(real_git: &Path, globals: &[OsString], root: &Path) -> Result<PathBuf> {
    let output = Command::new(real_git)
        .args(globals)
        .args(["rev-parse", "--absolute-git-dir"])
        .output()
        .with_context(|| format!("run real Git at {}", real_git.display()))?;
    if !output.status.success() {
        bail!(
            "cannot locate Git metadata for {}: {}",
            root.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let git_dir =
        path_from_bytes(trim_line_ending(&output.stdout)).context("decode Git metadata path")?;
    let canonical_root = fs::canonicalize(root)
        .with_context(|| format!("canonicalize project {}", root.display()))?;
    let canonical_git = fs::canonicalize(&git_dir)
        .with_context(|| format!("canonicalize Git metadata {}", git_dir.display()))?;
    if !canonical_git.starts_with(canonical_root.join(".git")) {
        bail!(
            "Git metadata for {} lives outside the project at {}; Flash does not guard linked worktrees or submodules",
            root.display(),
            canonical_git.display()
        );
    }
    Ok(canonical_git)
}

fn command_text(args: &[OsString]) -> String {
    if args.is_empty() {
        return "git".to_string();
    }
    let mut command = String::from("git");
    for arg in args {
        command.push(' ');
        command.push_str(&arg.to_string_lossy());
    }
    command
}

fn trim_line_ending(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    String::from_utf8(bytes.to_vec())
        .map(PathBuf::from)
        .map_err(|_| anyhow::anyhow!("path is not valid UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkpoint_that_kept_seeing_changes_says_what_to_do() {
        let error = anyhow::Error::from(flash_engine::Error::WorkspaceChanged {
            path: PathBuf::from("target/out/a.o"),
        })
        .context("checkpoint failed; Git was not run");
        let hint = block_hint(&error);
        assert!(hint.contains("still writing"), "{hint}");
        assert!(hint.contains("flash allow-once"), "{hint}");
    }

    #[test]
    fn other_failures_keep_the_general_hint() {
        let error = anyhow::anyhow!("something else broke");
        assert_eq!(
            block_hint(&error),
            "fix the problem and retry, or run `flash allow-once`"
        );
    }
}
