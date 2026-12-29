//! Git guard execution.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use flash_engine::vault::quota;
use flash_engine::{ObjectId, SnapshotKind, Vault, checkpoint};

use crate::enrolled;
use crate::events;
use crate::guard::classify::{
    Classification, CommandSet, Decision, GitConfig, Resolution, classify_resolved,
    effective_working_dir, global_options, init_separate_git_dir_target_resolved,
    is_ordinary_init_resolved, resolve_invocation, worktree_add_target_resolved,
    worktree_remove_target_resolved,
};
use crate::guard::config::{os_string_from_bytes, sanitize_git_probe};
use crate::guard::hint::{self, ExternalGitMetadata, PartnerUnavailable, VaultMissing};
use crate::guard::linked_worktree::{self, GitMetadataLayout};
use crate::guard::locks::{wait_for_git_locks, wait_for_pair_locks};
use crate::pair::{self, PairRecord};
use crate::progress_line;
use crate::project;
use crate::trust;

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
            eprintln!("  reason: {}", hint::reason_text(&error));
            eprintln!(
                "  next:   {}",
                hint::block_hint(&error, hint::caller_is_interactive())
            );
            1
        }
    }
}

fn run_guard(git_args: &[OsString]) -> Result<u8> {
    // The registered home, not whatever `FLASH_HOME` says: see `trust`.
    let trusted = flash_engine::perf::time("guard.trust_home", trust::trusted_home)?;
    let home = trusted.path.clone();
    let real_git = flash_engine::perf::time("guard.read_real_git", || read_real_git(&home))?;
    let (config, resolution, commands) = flash_engine::perf::time("guard.resolve_config", || {
        resolve_with_config(&real_git, git_args)
    })?;
    let mut classification = match &resolution {
        Resolution::Resolved(resolved) => classify_resolved(resolved, &config, &commands),
        Resolution::ShellAlias => Classification::guard("shell alias"),
        Resolution::AliasLimit => Classification::guard("alias resolution limit"),
        Resolution::BadAlias => Classification::guard("unparseable alias"),
        Resolution::EmptyAlias => Classification::allow("empty alias"),
    };
    let resolved_args = match &resolution {
        Resolution::Resolved(resolved) => resolved.clone(),
        _ => git_args.to_vec(),
    };
    let globals = guard_context_globals(&resolved_args);

    // Commit, fetch and push can execute local hooks even when the Git
    // operation itself is otherwise classified as safe. Check those hooks
    // before allowing the command to bypass checkpointing.
    if classification.decision == Decision::Allow
        && command_hook_may_run(&real_git, &globals, &resolved_args)?
    {
        classification = Classification::guard("Git hook may execute local code");
    }
    if classification.decision == Decision::Allow {
        return exec_real_git(&real_git, git_args);
    }
    trusted.announce_ignored();

    let root = find_project_root(&real_git, &globals)?;
    // Ordinary `git init` outside any repository is a project-creation action,
    // not a mutation of an existing protected project. It is the sole init
    // exception; nested initialization must checkpoint the containing tree.
    if root.is_none() && is_ordinary_init_resolved(&resolved_args) {
        return exec_real_git(&real_git, git_args);
    }
    let Some(root) = root else {
        bail!("not inside a Git repository; run this command inside a repository");
    };
    let vault_path = project::vault_path(&home, &root)?;

    if !matches!(resolution, Resolution::Resolved(_)) {
        return allow_once_or_block(
            &home,
            &root,
            &vault_path,
            &real_git,
            git_args,
            hint::unresolvable_alias(),
        );
    }

    match guarded_steps(
        &home,
        &real_git,
        &config,
        &globals,
        &resolved_args,
        &root,
        &vault_path,
        git_args,
    ) {
        Ok(pending) => {
            let code = exec_real_git(&real_git, git_args);
            if let Some(pending) = pending {
                finish_pair(&pending, &real_git, &globals);
            }
            code
        }
        Err(error) => allow_once_or_block(&home, &root, &vault_path, &real_git, git_args, error),
    }
}

/// A paired checkpoint waiting for the command to finish so the branch heads
/// it left behind can be recorded.
pub(crate) struct PendingPair {
    vault_root: PathBuf,
    snapshot: ObjectId,
}

/// Record what the command did to shared branch heads. Best effort: the
/// command already ran, so a failure here only costs `flash undo` its ability
/// to put branches back, and it says so.
fn finish_pair(pending: &PendingPair, real_git: &Path, globals: &[OsString]) {
    let recorded = pair::snapshot_refs(real_git, globals).and_then(|after| {
        let head = pair::snapshot_head_branch(real_git, globals)?;
        pair::finish(&pending.vault_root, pending.snapshot, after, head)
    });
    if let Err(error) = recorded {
        eprintln!(
            "flash: warning: could not record the branch heads this command left ({error:#}); `flash undo` will not put branches back without --force"
        );
    }
}

/// The main repository's side of a paired checkpoint.
struct LinkedContext {
    main_workspace: PathBuf,
    main_vault: Vault,
    admin_dir: PathBuf,
}

/// Global `--bare` changes Git's repository interpretation, but `git --bare init`
/// still writes into the current workspace. Ignore that flag only while locating
/// the workspace and its existing `.git` directory so the checkpoint covers the
/// files that the bare init will create. The original arguments are still passed
/// unchanged to real Git after the checkpoint.
pub(crate) fn guard_context_globals(args: &[OsString]) -> Vec<OsString> {
    let mut globals = global_options(args);
    let command_index = globals.len();
    if args
        .get(command_index)
        .is_some_and(|arg| arg.as_os_str() == OsStr::new("init"))
    {
        globals.retain(|arg| arg.as_os_str() != OsStr::new("--bare"));
    }
    globals
}

pub(crate) fn resolve_with_config(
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn guarded_steps(
    home: &Path,
    real_git: &Path,
    config: &GitConfig,
    globals: &[OsString],
    resolved_args: &[OsString],
    root: &Path,
    vault_path: &Path,
    git_args: &[OsString],
) -> Result<Option<PendingPair>> {
    let _perf_fn = flash_engine::perf::span("guard.guarded_steps");
    let remove_target = worktree_remove_target_resolved(resolved_args);
    let add_target = worktree_add_target_resolved(resolved_args);
    if let Some(target) = add_target.as_deref() {
        validate_worktree_add_target(globals, root, target)?;
    }
    if let Some(target) = init_separate_git_dir_target_resolved(resolved_args) {
        validate_metadata_target(globals, root, &target, "separate Git directory")?;
    }
    if is_init_command(resolved_args) {
        if let Some(target) = global_path_option_target(globals, "--git-dir") {
            validate_metadata_target(globals, root, &target, "global --git-dir target")?;
        }
        if let Some(target) = global_path_option_target(globals, "--work-tree") {
            validate_metadata_target(globals, root, &target, "global --work-tree target")?;
        }
    }
    if project::is_disabled(vault_path) {
        // Say so on every guarded command: an agent that switched protection
        // off cannot also keep the transcript from showing it. The record goes
        // first and is required: a marker that is gone before the daemon looks
        // would otherwise leave nothing to report, so no record means no run.
        events::record(
            home,
            events::UNPROTECTED_RUN,
            Some(root),
            &command_text(git_args),
        )
        .with_context(|| {
            format!(
                "protection is OFF for {} and this command could not be recorded in {}; Git was not run",
                root.display(),
                events::FILE
            )
        })?;
        eprintln!(
            "flash: protection is OFF for {}; this command runs with no checkpoint (the user can turn it back on with `flash on`)",
            root.display()
        );
        if let Some(target) = remove_target {
            checkpoint_worktree_target(home, globals, &target)?;
        }
        return Ok(None);
    }
    let linked = match linked_worktree::inspect(real_git, globals, root)? {
        GitMetadataLayout::InProject { git_dir } => {
            wait_for_git_locks(&git_dir)?;
            None
        }
        GitMetadataLayout::LinkedWorktree {
            git_dir,
            main_workspace,
            common_dir,
            ..
        } if pair::command_is_supported(resolved_args, config) => {
            // Before anything is saved: an unprotected main repository blocks
            // the command and leaves no snapshot behind.
            let main_vault = open_partner(home, root, &main_workspace)?;
            wait_for_pair_locks(&git_dir, &common_dir)?;
            Some(LinkedContext {
                main_workspace,
                main_vault,
                admin_dir: git_dir,
            })
        }
        GitMetadataLayout::LinkedWorktree { main_workspace, .. } => {
            let reason = pair::unsupported_reason(resolved_args, config)
                .unwrap_or("this Git command is not supported for linked-worktree recovery");
            bail!(
                "linked-worktree command blocked: {reason}; linked worktree {} shares its Git data with main repository {}, so Flash cannot undo this command from here; Git was not run",
                root.display(),
                main_workspace.display()
            );
        }
        other => return Err(external_metadata_error(other, root)),
    };
    let paired_admin = linked.as_ref().map(|linked| linked.admin_dir.as_path());
    ensure_git_state_paths_are_covered(root, paired_admin, globals)?;
    if let Some(target) = remove_target {
        checkpoint_worktree_target(home, globals, &target)?;
    }
    let vault = if vault_path.is_dir() {
        // Fills in the record for a project enrolled before records existed.
        let _ = enrolled::ensure(home, root);
        Vault::open(vault_path).with_context(|| {
            format!(
                "project {} is not protected; run `flash on` there",
                root.display()
            )
        })?
    } else {
        // Never-enrolled and enrolled-then-vanished look alike without the
        // record. Only the first may be enrolled here.
        if enrolled::exists(home, root)? {
            return Err(VaultMissing {
                root: root.to_path_buf(),
                vault: vault_path.to_path_buf(),
            }
            .into());
        }
        let vault = auto_enroll(home, root, vault_path)?;
        let _ = enrolled::refresh(home, root);
        // A vault that appears on a guarded command is not one `flash on` made.
        events::record_best_effort(home, "auto-enroll", Some(root), &command_text(git_args));
        vault
    };
    let command = command_text(git_args);
    let what = saving_before(git_args);
    let mut pending = None;
    if let Some(linked) = linked {
        let refs_before = pair::snapshot_refs(real_git, globals)
            .context("could not read the branch heads; Git was not run")?;
        let head_before = pair::snapshot_head_branch(real_git, globals)
            .context("could not read which branch HEAD is on; Git was not run")?;
        let partner_snapshot = progress_line::watch(&what, || {
            checkpoint(
                &linked.main_vault,
                &linked.main_workspace,
                SnapshotKind::Manual,
                Some(format!(
                    "{}guard: {command} in {}",
                    pair::PARTNER_LABEL_PREFIX,
                    root.display()
                )),
            )
        })
        .context("checkpoint of the main repository failed; Git was not run")?;
        // Not a guard save, so ask here whether it filled that vault.
        quota::ensure_under_limit(&linked.main_vault)
            .context("the save of the main repository filled its vault; Git was not run")?;
        let snapshot = progress_line::watch(&what, || {
            checkpoint(
                &vault,
                root,
                SnapshotKind::Guard,
                Some(format!("guard: {command}{}", pair::PAIRED_SUFFIX)),
            )
        })
        .context("checkpoint failed; Git was not run")?;
        let admin_name = linked
            .admin_dir
            .file_name()
            .and_then(|name| name.to_str())
            .context("the worktree's Git directory name is not valid UTF-8; Git was not run")?
            .to_string();
        pair::write(
            vault.root(),
            &PairRecord {
                worktree_snapshot: snapshot,
                partner_snapshot,
                partner_workspace: linked.main_workspace,
                admin_name,
                command: command.clone(),
                time_ms: now_ms(),
                refs_before,
                refs_after: None,
                scope: Some(head_before.into_iter().collect()),
            },
        )
        .context("could not record the pair of snapshots; Git was not run")?;
        pending = Some(PendingPair {
            vault_root: vault.root().to_path_buf(),
            snapshot,
        });
    } else {
        progress_line::watch(&what, || {
            checkpoint(
                &vault,
                root,
                SnapshotKind::Guard,
                Some(format!("guard: {command}")),
            )
        })
        .context("checkpoint failed; Git was not run")?;
    }
    if !crate::service::daemon_is_fresh(home) {
        eprintln!(
            "flash: warning: the background watcher is not running; this Git command is checkpointed, but ordinary filesystem changes are not being captured. Start `flash daemon` under a supervisor or run `flash setup` to install the service"
        );
    }
    Ok(pending)
}

/// The main repository's vault, for the second half of a paired checkpoint.
/// It must already exist and be on: the guard never enrols or enables it.
fn open_partner(home: &Path, root: &Path, main_workspace: &Path) -> Result<Vault> {
    let vault_path = project::vault_path(home, main_workspace)?;
    if !vault_path.is_dir() {
        if enrolled::exists(home, main_workspace)? {
            return Err(VaultMissing {
                root: main_workspace.to_path_buf(),
                vault: vault_path,
            }
            .into());
        }
        return Err(PartnerUnavailable {
            root: root.to_path_buf(),
            main_workspace: main_workspace.to_path_buf(),
            off: false,
        }
        .into());
    }
    if project::is_disabled(&vault_path) {
        return Err(PartnerUnavailable {
            root: root.to_path_buf(),
            main_workspace: main_workspace.to_path_buf(),
            off: true,
        }
        .into());
    }
    Vault::open(&vault_path).with_context(|| {
        format!(
            "main repository {} is not protected; run `flash on` there",
            main_workspace.display()
        )
    })
}

fn now_ms() -> u64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}

fn is_init_command(args: &[OsString]) -> bool {
    let command_index = global_options(args).len();
    args.get(command_index)
        .is_some_and(|arg| arg.as_os_str() == OsStr::new("init"))
}

fn global_path_option_target(globals: &[OsString], option: &str) -> Option<OsString> {
    let option_bytes = option.as_bytes();
    let mut target = None;
    let mut index = 0;
    while index < globals.len() {
        let bytes = globals[index].as_encoded_bytes();
        if bytes == option_bytes {
            target = globals.get(index + 1).cloned();
            index += 2;
            continue;
        }
        let mut attached_prefix = option_bytes.to_vec();
        attached_prefix.push(b'=');
        if let Some(value) = bytes.strip_prefix(attached_prefix.as_slice()) {
            // Preserve an explicit empty value too. Git will reject it, but
            // the guard must not silently treat a later option as effective.
            target = Some(os_string_from_bytes(value));
            index += 1;
            continue;
        }
        index += 1;
        // Skip values belonging to other global options so a path whose
        // literal text happens to equal `--git-dir` or `--work-tree` is never
        // misinterpreted as another option. Preserve the last occurrence,
        // matching Git's last-option-wins behaviour.
        if matches!(
            bytes,
            b"-C"
                | b"-c"
                | b"--git-dir"
                | b"--work-tree"
                | b"--namespace"
                | b"--config-env"
                | b"--super-prefix"
                | b"--attr-source"
        ) {
            index += 1;
        }
    }
    target
}

/// A separate Git directory is outside the normal working-tree snapshot unless
/// it remains within the protected project. Reject external metadata targets
/// rather than claiming that a checkpoint of the worktree protects them.
fn validate_metadata_target(
    globals: &[OsString],
    root: &Path,
    target: &OsStr,
    description: &str,
) -> Result<()> {
    let cwd = effective_working_dir(globals).map_err(anyhow::Error::msg)?;
    let target_path = Path::new(target);
    let absolute = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        cwd.join(target_path)
    };
    let check_path = if fs::symlink_metadata(&absolute).is_ok() {
        fs::canonicalize(&absolute)
            .with_context(|| format!("resolve {description} {}", absolute.display()))?
    } else {
        let parent = absolute.parent().unwrap_or(&cwd);
        fs::canonicalize(parent)
            .with_context(|| format!("resolve parent of {description} {}", absolute.display()))?
    };
    let root = fs::canonicalize(root).context("resolve protected project root")?;
    if !check_path.starts_with(&root) {
        bail!(
            "{description} {} is outside protected project {}; Flash cannot checkpoint it",
            absolute.display(),
            root.display()
        );
    }
    Ok(())
}

/// Worktree creation writes files in its destination as well as metadata in
/// the source repository. This implementation can recover the source project
/// snapshot, so it requires the destination (or its nearest existing parent)
/// to remain inside that same project. External destinations are rejected
/// rather than falsely claiming they are protected.
fn validate_worktree_add_target(globals: &[OsString], root: &Path, target: &OsStr) -> Result<()> {
    let cwd = effective_working_dir(globals).map_err(anyhow::Error::msg)?;
    let target_path = Path::new(target);
    let absolute = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        cwd.join(target_path)
    };
    let check_path = if fs::symlink_metadata(&absolute).is_ok() {
        fs::canonicalize(&absolute)
            .with_context(|| format!("resolve worktree destination {}", absolute.display()))?
    } else {
        let parent = absolute.parent().unwrap_or(&cwd);
        fs::canonicalize(parent).with_context(|| {
            format!(
                "resolve parent of worktree destination {}",
                absolute.display()
            )
        })?
    };
    let root = fs::canonicalize(root).context("resolve protected project root")?;
    if !check_path.starts_with(&root) {
        bail!(
            "worktree destination {} is outside protected project {}; Flash cannot checkpoint files created there",
            absolute.display(),
            root.display()
        );
    }
    Ok(())
}

pub(crate) fn command_hook_may_run(
    real_git: &Path,
    globals: &[OsString],
    args: &[OsString],
) -> Result<bool> {
    let _perf_fn = flash_engine::perf::span("guard.hook_probe");
    let command_index = global_options(args).len();
    let command = args.get(command_index).and_then(|arg| arg.to_str());
    let hooks: &[&str] = match command {
        Some("push") => &["pre-push"],
        Some("commit") => &[
            "pre-commit",
            "prepare-commit-msg",
            "commit-msg",
            "post-commit",
            "reference-transaction",
            "pre-auto-gc",
        ],
        Some("fetch") => &["reference-transaction", "pre-auto-gc"],
        Some("remote")
            if args.get(command_index + 1).and_then(|arg| arg.to_str()) == Some("update") =>
        {
            &["reference-transaction", "pre-auto-gc"]
        }
        _ => return Ok(false),
    };
    for hook in hooks {
        if git_hook_is_executable(real_git, globals, hook)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Ask Git for the effective hook path. A configured hooksPath is handled by
/// command_execution_risk() and forces checkpointing for every command; this
/// helper covers the repository's normal .git/hooks directory.
fn git_hook_is_executable(real_git: &Path, globals: &[OsString], hook_name: &str) -> Result<bool> {
    let hook_name = format!("hooks/{hook_name}");
    flash_engine::perf::add("subprocess.git", 1);
    let mut command = Command::new(real_git);
    sanitize_git_probe(&mut command);
    let output = command
        .args(globals)
        .args(["rev-parse", "--path-format=absolute", "--git-path"])
        .arg(&hook_name)
        .output()
        .with_context(|| format!("resolve Git hook path {hook_name}"))?;
    if !output.status.success() {
        // Failure to resolve an execution hook is not evidence of safety.
        return Ok(true);
    }
    let path_bytes = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
    let hook = path_from_bytes(path_bytes).context("decode Git hook path")?;
    let metadata = match fs::metadata(hook) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Ok(true),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        Ok(metadata.is_file())
    }
}

fn allow_once_or_block(
    home: &Path,
    root: &Path,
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
        events::record_best_effort(home, "allow-once-used", Some(root), &command_text(git_args));
        return exec_real_git(real_git, git_args);
    }
    Err(error)
}

pub(crate) fn auto_enroll(home: &Path, root: &Path, vault_path: &Path) -> Result<Vault> {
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

fn ensure_git_state_paths_are_covered(
    workspace: &Path,
    paired_git_admin: Option<&Path>,
    globals: &[OsString],
) -> Result<()> {
    let namespace_option = globals.iter().any(|arg| {
        let bytes = arg.as_encoded_bytes();
        bytes == b"--namespace" || bytes.starts_with(b"--namespace=")
    });
    if paired_git_admin.is_some()
        && (namespace_option || std::env::var_os("GIT_NAMESPACE").is_some())
    {
        bail!(
            "GIT_NAMESPACE (or --namespace) changes which shared refs are visible, but linked-worktree undo does not persist the namespace context; Git was not run"
        );
    }
    let workspace = fs::canonicalize(workspace)
        .with_context(|| format!("resolve workspace {}", workspace.display()))?;
    let mut covered_roots = vec![workspace];
    if let Some(git_admin) = paired_git_admin {
        covered_roots.push(fs::canonicalize(git_admin).with_context(|| {
            format!("resolve linked-worktree Git admin {}", git_admin.display())
        })?);
    }
    let cwd = effective_working_dir(globals).map_err(anyhow::Error::msg)?;

    for variable in ["GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY"] {
        let Some(value) = std::env::var_os(variable) else {
            continue;
        };
        let value = PathBuf::from(value);
        if value.as_os_str().is_empty() {
            bail!(
                "{variable} is empty; Flash cannot identify the Git state path, so Git was not run"
            );
        }
        // Git resolves a relative path from the directory it runs in, or from
        // the work tree's top level once it has changed into it, depending on
        // the command. Both readings must stay covered.
        let candidates = if value.is_absolute() {
            vec![value]
        } else {
            vec![cwd.join(&value), covered_roots[0].join(&value)]
        };
        for absolute in candidates {
            let resolved = resolve_git_state_path(&absolute)
                .with_context(|| format!("resolve {variable} path {}", absolute.display()))?;
            if !covered_roots.iter().any(|root| resolved.starts_with(root)) {
                bail!(
                    "{variable} points outside Flash's checkpoint coverage ({}); unset {variable} or move it inside the workspace, because Git was not run",
                    resolved.display()
                );
            }
        }
    }
    Ok(())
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
    progress_line::watch("saving a snapshot before git worktree remove", || {
        checkpoint(
            &vault,
            &target_root,
            SnapshotKind::Guard,
            Some(format!("guard: worktree remove {}", target_root.display())),
        )
    })
    .context("checkpoint target worktree failed; Git was not run")?;
    Ok(())
}

fn resolve_git_state_path(path: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            return fs::canonicalize(path)
                .with_context(|| format!("resolve Git state path {}", path.display()));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("inspect Git state path {}", path.display()));
        }
    }
    let parent = path
        .parent()
        .context("Git state path has no parent directory")?;
    let name = path
        .file_name()
        .context("Git state path has no file name")?;
    Ok(fs::canonicalize(parent)
        .with_context(|| format!("resolve parent of Git state path {}", path.display()))?
        .join(name))
}

pub(crate) fn read_real_git(home: &Path) -> Result<PathBuf> {
    let record = home.join("real-git");
    let saved_bytes = fs::read(&record).ok();
    let saved_path = saved_bytes
        .as_deref()
        .map(trim_line_ending)
        .filter(|bytes| !bytes.is_empty())
        .and_then(|bytes| path_from_bytes(bytes).ok());

    // find_real_git validates the saved path (including executable and wrapper
    // identity) and falls back to the next real Git on PATH if it went stale.
    let real_git = project::find_real_git(home).with_context(|| {
        format!(
            "saved real Git path {} is missing or unusable; run `flash setup`",
            record.display()
        )
    })?;
    let saved_is_current = saved_path.as_ref().is_some_and(|saved| {
        saved.is_absolute() && fs::canonicalize(saved).ok().as_ref() == Some(&real_git)
    });
    if saved_is_current {
        return Ok(real_git);
    }

    // A package-manager upgrade can move Git while the wrapper's absolute
    // record still names the old path. Resolve the next real Git on PATH,
    // skipping Flash's own wrapper, so even read-only commands keep working.
    let previous = saved_path
        .as_deref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "missing or invalid".to_string());
    let detail = format!(
        "saved real Git path {previous} was unavailable; using {}",
        real_git.display()
    );
    events::record_best_effort(home, "real-git-fallback", None, &detail);

    let mut replacement = project::path_bytes(&real_git);
    replacement.push(b'\n');
    match project::write_private_atomic(&record, &replacement) {
        Ok(()) => eprintln!("flash: warning: {detail}; the record was updated"),
        Err(error) => eprintln!(
            "flash: warning: {detail}; could not update {}: {error:#}",
            record.display()
        ),
    }
    Ok(real_git)
}

pub(crate) fn find_project_root(real_git: &Path, globals: &[OsString]) -> Result<Option<PathBuf>> {
    let _perf_fn = flash_engine::perf::span("guard.find_root");
    flash_engine::perf::add("subprocess.git", 1);
    let mut command = Command::new(real_git);
    sanitize_git_probe(&mut command);
    let output = command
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
    let _perf_fn = flash_engine::perf::span("guard.exec_real_git");
    flash_engine::perf::add("subprocess.git", 1);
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

/// The block for a checkout whose Git data is not covered by its own project.
fn external_metadata_error(layout: GitMetadataLayout, root: &Path) -> anyhow::Error {
    match layout {
        GitMetadataLayout::InProject { .. } => {
            anyhow::anyhow!("internal error: project-local Git metadata is not external")
        }
        GitMetadataLayout::LinkedWorktree {
            git_dir,
            main_workspace,
            ..
        } => ExternalGitMetadata {
            root: root.to_path_buf(),
            git_dir,
            main_workspace: Some(main_workspace),
        }
        .into(),
        GitMetadataLayout::External { git_dir } => ExternalGitMetadata {
            root: root.to_path_buf(),
            git_dir,
            main_workspace: None,
        }
        .into(),
    }
}

/// Names only the subcommand: arguments can be long, or hold a URL's password.
fn saving_before(args: &[OsString]) -> String {
    let subcommand = args.get(global_options(args).len());
    match subcommand {
        Some(name) => format!("saving a snapshot before git {}", name.to_string_lossy()),
        None => "saving a snapshot before git".to_string(),
    }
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
    fn global_path_option_uses_last_value_and_skips_other_option_values() {
        let globals = [
            "--namespace",
            "--git-dir",
            "/tmp/first.git",
            "--work-tree=/tmp/worktree",
            "--git-dir=/tmp/last.git",
        ]
        .into_iter()
        .map(OsString::from)
        .collect::<Vec<_>>();
        assert_eq!(
            global_path_option_target(&globals, "--git-dir"),
            Some(OsString::from("/tmp/last.git"))
        );
        assert_eq!(
            global_path_option_target(&globals, "--work-tree"),
            Some(OsString::from("/tmp/worktree"))
        );
    }

    #[test]
    fn bare_init_uses_the_existing_worktree_for_guard_context() {
        let args = ["--bare", "-C", ".", "init"]
            .into_iter()
            .map(OsString::from)
            .collect::<Vec<_>>();
        assert_eq!(
            guard_context_globals(&args),
            vec![OsString::from("-C"), OsString::from(".")]
        );
    }
}
