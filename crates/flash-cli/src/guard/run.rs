//! Git guard execution.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::guard::classify::{AliasMap, Decision, classify, global_options};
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
            if is_low_disk(&error) {
                eprintln!("  next:   free space, or run `flash allow-once`");
            } else {
                eprintln!("  next:   fix the problem and retry, or run `flash allow-once`");
            }
            1
        }
    }
}

fn run_guard(git_args: &[OsString]) -> Result<u8> {
    let home = project::flash_home()?;
    let real_git = read_real_git(&home)?;
    let globals = global_options(git_args);
    let root = find_project_root(&real_git, &globals)?;
    let aliases = match &root {
        Some(root) => load_aliases(&real_git, root)?,
        None => AliasMap::new(),
    };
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
        aliases.insert(OsString::from(name), expansion);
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

fn is_low_disk(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<flash_engine::Error>(),
            Some(flash_engine::Error::LowDiskSpace { .. })
        )
    })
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
