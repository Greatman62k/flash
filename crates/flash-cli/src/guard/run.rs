//! Git guard execution.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::guard::classify::{
    AliasMap, Decision, classify, command_line_aliases, global_options, worktree_remove_target,
};
use crate::project;

const GIT_LOCK_WAIT: Duration = Duration::from_secs(5);
const GIT_LOCK_POLL: Duration = Duration::from_millis(100);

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
    let globals = global_options(git_args);
    let root = find_project_root(&real_git, &globals)?;
    let mut aliases = match &root {
        Some(root) => load_aliases(&real_git, root)?,
        None => AliasMap::new(),
    };
    aliases.extend(command_line_aliases(git_args));
    let classification = classify(git_args, &aliases);
    if classification.decision == Decision::Allow {
        return exec_real_git(&real_git, git_args);
    }

    let Some(root) = root else {
        bail!("not inside a Git repository; run this command inside a repository");
    };
    let vault_path = project::vault_path(&home, &root)?;
    if project::is_disabled(&vault_path) {
        return exec_real_git(&real_git, git_args);
    }
    let git_dir = git_dir_inside_project(&real_git, &globals, &root)?;
    wait_for_git_locks(&git_dir)?;
    if let Some(target) = worktree_remove_target(git_args, &aliases) {
        checkpoint_worktree_target(&home, &target)?;
    }
    let vault = if vault_path.is_dir() {
        Vault::open(&vault_path).with_context(|| {
            format!(
                "project {} is not protected; run `flash on` there",
                root.display()
            )
        })?
    } else {
        auto_enroll(&home, &root, &vault_path)?
    };
    let label = Some(format!("guard: {}", command_text(git_args)));
    if let Err(error) = checkpoint(&vault, &root, SnapshotKind::Guard, label) {
        if project::take_allow_once(&vault_path)? {
            eprintln!(
                "flash: allowing one guarded command without a checkpoint: {}",
                command_text(git_args)
            );
            return exec_real_git(&real_git, git_args);
        }
        return Err(error).context("checkpoint failed; Git was not run");
    }
    exec_real_git(&real_git, git_args)
}

fn checkpoint_worktree_target(home: &Path, target: &OsStr) -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    let target_path = Path::new(target).to_path_buf();
    let target_path = if target_path.is_absolute() {
        target_path
    } else {
        current.join(target_path)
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
    path_from_bytes(bytes).with_context(|| format!("decode real Git path {}", path.display()))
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

fn load_aliases(real_git: &Path, root: &Path) -> Result<AliasMap> {
    let output = Command::new(real_git)
        .arg("-C")
        .arg(root)
        .args(["config", "--get-regexp", "^alias\\."])
        .output()
        .with_context(|| format!("read Git aliases in {}", root.display()))?;
    if !output.status.success() {
        if output.status.code() == Some(1) {
            return Ok(AliasMap::new());
        }
        bail!(
            "read Git aliases in {}: {}",
            root.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let mut aliases = AliasMap::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((key, value)) = line.split_once(' ') else {
            continue;
        };
        let Some(name) = key.strip_prefix("alias.") else {
            continue;
        };
        let expansion = value
            .split_whitespace()
            .map(OsString::from)
            .collect::<Vec<_>>();
        aliases.insert(OsString::from(name.to_ascii_lowercase()), expansion);
    }
    Ok(aliases)
}

fn exec_real_git(real_git: &Path, args: &[OsString]) -> Result<u8> {
    let status = Command::new(real_git)
        .args(args)
        .status()
        .with_context(|| format!("run real Git at {}", real_git.display()))?;
    Ok(status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or(1))
}

fn block_hint(error: &anyhow::Error) -> &'static str {
    if is_low_disk(error) {
        "free space, or run `flash allow-once`"
    } else if error
        .chain()
        .any(|cause| cause.to_string().contains("outside the project"))
    {
        "run inside the main repository; Flash does not guard linked worktrees"
    } else {
        "fix the problem and retry, or run `flash allow-once`"
    }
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

fn wait_for_git_locks(git_dir: &Path) -> Result<()> {
    let deadline = Instant::now() + GIT_LOCK_WAIT;
    loop {
        match find_git_lock(git_dir)? {
            None => return Ok(()),
            Some(lock) if Instant::now() >= deadline => {
                bail!(
                    "Git lock file {} did not clear within 5 seconds; finish or remove the Git operation and retry",
                    lock.display()
                );
            }
            Some(_) => std::thread::sleep(GIT_LOCK_POLL),
        }
    }
}

fn find_git_lock(dir: &Path) -> Result<Option<PathBuf>> {
    let entries = fs::read_dir(dir)
        .with_context(|| format!("read Git metadata directory {}", dir.display()))?;
    for entry in entries {
        let entry =
            entry.with_context(|| format!("read Git metadata directory {}", dir.display()))?;
        let file_type = entry
            .file_type()
            .with_context(|| format!("stat {}", entry.path().display()))?;
        if file_type.is_dir() {
            if entry.file_name() == OsStr::new("objects") {
                continue;
            }
            if let Some(lock) = find_git_lock(&entry.path())? {
                return Ok(Some(lock));
            }
        } else if file_type.is_file() && ends_with_lock(&entry.file_name()) {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn ends_with_lock(name: &OsStr) -> bool {
    use std::os::unix::ffi::OsStrExt;

    name.as_bytes().ends_with(b".lock")
}

#[cfg(not(unix))]
fn ends_with_lock(name: &OsStr) -> bool {
    name.to_string_lossy().ends_with(".lock")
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
