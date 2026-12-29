//! `rm` and `mv` shims used only under `flash run`.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::events;
use crate::guard::hint;
use crate::guard::hook::clears_the_way;
use crate::identity;
use crate::progress_line;
use crate::project::{self, EnrolledProject};
use crate::trust;

mod mv_args;
mod option_order;
mod outside;
mod targets;
use option_order::OptionOrder;
use targets::{target_paths, targets_affect_workspace};

pub fn run(args: Vec<OsString>) -> u8 {
    let Some(argv0) = args.first() else {
        eprintln!("flash: shim invoked without a tool name");
        return 1;
    };
    let Some(tool) = Path::new(argv0).file_stem().and_then(OsStr::to_str) else {
        eprintln!("flash: shim tool name is not valid UTF-8");
        return 1;
    };
    let tool_args = &args[1..];
    let real = match find_real_tool(tool) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("flash: {error}");
            return 127;
        }
    };
    if let Err(error) = checkpoint_if_needed(tool, tool_args) {
        eprintln!(
            "flash: BLOCKED {tool} {}\n  reason: {}\n  next: {}",
            arguments_text(tool_args),
            hint::reason_text(&error),
            hint::shim_hint(hint::caller_is_interactive())
        );
        return 1;
    }
    exec_real(&real, tool_args)
}

fn checkpoint_if_needed(tool: &str, args: &[OsString]) -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    // No save can succeed until what stops it is out of the way.
    let words: Option<Vec<&str>> = args.iter().map(|arg| arg.to_str()).collect();
    if words.is_some_and(|words| clears_the_way(tool, &words, &current)) {
        return Ok(());
    }
    // The registered home, not whatever `FLASH_HOME` says: see `trust`.
    let trusted = trust::trusted_home()?;
    trusted.announce_ignored();
    let orders = OptionOrder::possible_from_environment();
    checkpoint_for_home(tool, args, &current, &trusted.path, orders)?;
    if tool != "rm" {
        return Ok(());
    }
    let taken: Vec<_> = orders
        .iter()
        .flat_map(|order| target_paths(tool, &current, args, *order))
        .collect();
    let taken: Vec<&Path> = taken.iter().map(|target| target.path.as_path()).collect();
    outside::keep(&trusted.path, &taken, args)
}

fn checkpoint_for_home(
    tool: &str,
    args: &[OsString],
    current: &Path,
    home: &Path,
    orders: &[OptionOrder],
) -> Result<()> {
    let orders_targets = |order: &OptionOrder| target_paths(tool, current, args, *order);
    // One reading of the command line per order the real tool may use; the
    // command counts as touching what any of them says it touches.
    let targets: Vec<_> = orders.iter().flat_map(orders_targets).collect();

    // Before anything is judged by path, catch up with projects that moved.
    let paths: Vec<&Path> = targets.iter().map(|target| target.path.as_path()).collect();
    follow_moved_projects(home, current, &paths)?;

    let enrolled = project::enrolled_projects_report(home)?;
    if !enrolled.errors.is_empty() {
        bail!(
            "cannot safely inspect all enrolled workspaces: {}",
            enrolled.errors.join("; ")
        );
    }

    // The vault directory is also where the daemon discovers WORKSPACE. Once
    // it is deleted, it disappears from that listing, but the separate
    // enrolment record remains. Never let rm/mv silently operate on such a
    // workspace without a checkpoint.
    for (vault_root, workspace) in crate::enrolled::recorded_projects(home)? {
        if !targets_affect_workspace(&targets, &workspace) {
            continue;
        }
        if !recorded_vault_matches(&vault_root, &workspace)? {
            bail!(
                "project {} was enrolled but its vault is missing or incomplete at {}; run `flash on` there to recreate it (earlier history may be lost)",
                workspace.display(),
                vault_root.display()
            );
        }
    }

    for project in enrolled.projects {
        let workspace = match fs::canonicalize(&project.workspace) {
            Ok(workspace) => workspace,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("resolve enrolled workspace {}", project.workspace.display())
                });
            }
        };
        if !targets_affect_workspace(&targets, &workspace) {
            continue;
        }
        if project::is_disabled(&project.vault_root) {
            // Recorded first, and required: see the Git guard for why.
            let detail = format!("{tool} {}", arguments_text(args));
            events::record(home, events::UNPROTECTED_RUN, Some(&workspace), &detail).with_context(
                || {
                    format!(
                        "protection is OFF for {} and {tool} could not be recorded in {}; {tool} was not run",
                        workspace.display(),
                        events::FILE
                    )
                },
            )?;
            eprintln!(
                "flash: protection is OFF for {}; {tool} runs with no checkpoint (the user can turn it back on with `flash on`)",
                workspace.display()
            );
            continue;
        }
        checkpoint_project(tool, &project, &workspace)?;
    }
    Ok(())
}

/// Find enrolled projects that moved, looking where this command is about to
/// act: the folder it runs in, each target, the folders above and directly
/// inside it, and beside each project's old path.
fn follow_moved_projects(home: &Path, current: &Path, targets: &[&Path]) -> Result<()> {
    let projects = project::enrolled_projects_report(home)?.projects;
    let followed = identity::follow_beside(home, projects.iter().map(|p| p.vault_root.as_path()));
    if let Some(error) = followed.errors.into_iter().next() {
        return Err(error);
    }
    let lost = followed.lost;
    if lost.is_empty() {
        return Ok(());
    }
    for target in targets.iter().copied().chain([current]) {
        let children = fs::read_dir(target)
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path());
        for candidate in target.ancestors().map(Path::to_path_buf).chain(children) {
            identity::follow_if_lost(home, &lost, &candidate)?;
        }
    }
    Ok(())
}

/// A durable record is authoritative even if the vault has been partly
/// removed. Require a real vault directory and a regular WORKSPACE marker that
/// still points at the recorded workspace before allowing destructive shims.
fn recorded_vault_matches(vault_root: &Path, workspace: &Path) -> Result<bool> {
    let vault_metadata = match fs::symlink_metadata(vault_root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| format!("stat vault {}", vault_root.display()));
        }
    };
    if !vault_metadata.file_type().is_dir() {
        return Ok(false);
    }

    let marker = vault_root.join("WORKSPACE");
    let marker_metadata = match fs::symlink_metadata(&marker) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("stat workspace marker {}", marker.display()));
        }
    };
    if !marker_metadata.file_type().is_file() {
        return Ok(false);
    }
    let bytes =
        fs::read(&marker).with_context(|| format!("read workspace marker {}", marker.display()))?;
    let marked_workspace = project::path_from_bytes(&bytes)
        .with_context(|| format!("decode workspace marker {}", marker.display()))?;
    if marked_workspace == workspace {
        return Ok(true);
    }

    // Accept equivalent canonical paths for records written by earlier Flash
    // versions, but do not treat a different workspace as this project's vault.
    Ok(fs::canonicalize(&marked_workspace)
        .ok()
        .is_some_and(|marked| {
            fs::canonicalize(workspace)
                .ok()
                .is_some_and(|recorded| marked == recorded)
        }))
}

fn checkpoint_project(tool: &str, project: &EnrolledProject, workspace: &Path) -> Result<()> {
    let vault = Vault::open(&project.vault_root)?;
    progress_line::watch(&format!("saving a snapshot before {tool}"), || {
        checkpoint(
            &vault,
            workspace,
            SnapshotKind::Guard,
            Some(format!("{tool} shim")),
        )
    })?;
    Ok(())
}

fn find_real_tool(tool: &str) -> Result<PathBuf> {
    let current = std::env::current_exe()
        .ok()
        .and_then(|path| fs::canonicalize(path).ok());
    let path_env = std::env::var_os("PATH").context("PATH is not set")?;
    for dir in std::env::split_paths(&path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(tool);
        if !crate::setup::is_executable_file(&candidate) {
            continue;
        }
        let canonical = fs::canonicalize(&candidate).ok();
        if canonical.as_ref() == current.as_ref() {
            continue;
        }
        return Ok(candidate);
    }
    bail!("real {tool} not found on PATH; remove the Flash shim or fix PATH")
}

fn exec_real(real: &Path, args: &[OsString]) -> u8 {
    flash_engine::perf::add("subprocess.git", 1);
    let mut command = Command::new(real);
    command.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = command.exec();
        eprintln!("flash: cannot run {}: {error}", real.display());
        match error.kind() {
            std::io::ErrorKind::NotFound => 127,
            std::io::ErrorKind::PermissionDenied => 126,
            _ => 1,
        }
    }
    #[cfg(not(unix))]
    {
        match command.status() {
            Ok(status) => status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
            Err(error) => {
                eprintln!("flash: cannot run {}: {error}", real.display());
                1
            }
        }
    }
}

fn arguments_text(args: &[OsString]) -> String {
    let mut out = String::new();
    for arg in args {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&Path::new(arg).display().to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rm_and_mv_block_a_recorded_workspace_when_its_vault_vanished() {
        let temp = tempfile::tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let workspace = temp.path().join("repo");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::create_dir_all(&home).expect("create Flash home");
        let vault = project::vault_path(&home, &workspace).expect("vault path");
        fs::create_dir_all(&vault).expect("create vault");
        crate::enrolled::refresh(&home, &workspace).expect("write enrolment record");
        fs::remove_dir_all(&vault).expect("delete vault");
        let target = workspace.join("important.txt").into_os_string();
        let rm_args = [target.clone()];
        let mv_args = [target, temp.path().join("moved.txt").into_os_string()];

        let error =
            checkpoint_for_home("rm", &rm_args, &workspace, &home, &[OptionOrder::Anywhere])
                .expect_err("missing vault must block rm shim");
        assert!(error.to_string().contains("vault is missing"), "{error:#}");
        let error =
            checkpoint_for_home("mv", &mv_args, &workspace, &home, &[OptionOrder::Anywhere])
                .expect_err("missing vault must block mv shim");
        assert!(error.to_string().contains("vault is missing"), "{error:#}");
    }

    #[test]
    fn rm_and_mv_block_when_a_vault_directory_lost_its_workspace_marker() {
        let temp = tempfile::tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let workspace = temp.path().join("repo");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::create_dir_all(&home).expect("create Flash home");
        let vault = project::vault_path(&home, &workspace).expect("vault path");
        fs::create_dir_all(&vault).expect("create vault");
        project::write_workspace(&vault, &workspace).expect("write workspace marker");
        crate::enrolled::refresh(&home, &workspace).expect("write enrolment record");
        fs::remove_file(vault.join("WORKSPACE")).expect("remove workspace marker");

        let rm_args = [workspace.join("important.txt").into_os_string()];
        let error =
            checkpoint_for_home("rm", &rm_args, &workspace, &home, &[OptionOrder::Anywhere])
                .expect_err("incomplete vault must block rm shim");
        assert!(
            error.to_string().contains("vault is missing or incomplete"),
            "{error:#}"
        );
    }

    #[test]
    fn rm_and_mv_block_when_a_vault_marker_points_at_another_workspace() {
        let temp = tempfile::tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let workspace = temp.path().join("repo");
        let other_workspace = temp.path().join("other-repo");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::create_dir_all(&other_workspace).expect("create other workspace");
        fs::create_dir_all(&home).expect("create Flash home");
        let vault = project::vault_path(&home, &workspace).expect("vault path");
        fs::create_dir_all(&vault).expect("create vault");
        project::write_workspace(&vault, &other_workspace).expect("write wrong workspace marker");
        crate::enrolled::refresh(&home, &workspace).expect("write enrolment record");

        let rm_args = [workspace.join("important.txt").into_os_string()];
        let error =
            checkpoint_for_home("rm", &rm_args, &workspace, &home, &[OptionOrder::Anywhere])
                .expect_err("mismatched vault must block rm shim");
        assert!(
            error.to_string().contains("vault is missing or incomplete"),
            "{error:#}"
        );
    }

    #[test]
    fn rm_and_mv_do_not_block_for_a_vanished_vault_outside_the_targets() {
        let temp = tempfile::tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let workspace = temp.path().join("repo");
        let outside = temp.path().join("outside.txt");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::create_dir_all(&home).expect("create Flash home");
        let vault = project::vault_path(&home, &workspace).expect("vault path");
        fs::create_dir_all(&vault).expect("create vault");
        crate::enrolled::refresh(&home, &workspace).expect("write enrolment record");
        fs::remove_dir_all(&vault).expect("delete vault");

        let rm_args = [outside.clone().into_os_string()];
        checkpoint_for_home("rm", &rm_args, temp.path(), &home, &[OptionOrder::Anywhere])
            .expect("unrelated rm target should not be blocked");
        let mv_args = [
            outside.into_os_string(),
            temp.path().join("destination.txt").into_os_string(),
        ];
        checkpoint_for_home("mv", &mv_args, temp.path(), &home, &[OptionOrder::Anywhere])
            .expect("unrelated mv target should not be blocked");
    }

    #[test]
    fn a_command_is_checked_under_every_order_the_real_tool_may_read_it_in() {
        let temp = tempfile::tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let workspace = temp.path().join("repo");
        let outside = temp.path().join("outside.txt");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::create_dir_all(&home).expect("create Flash home");
        let vault = project::vault_path(&home, &workspace).expect("vault path");
        fs::create_dir_all(&vault).expect("create vault");
        crate::enrolled::refresh(&home, &workspace).expect("write enrolment record");
        fs::remove_dir_all(&vault).expect("delete vault");

        // From inside the workspace, `rm OUTSIDE -rf` names nothing inside it
        // if `-rf` is an option, and a file named `-rf` inside it if not. A
        // vanished vault makes "touches the workspace" an error we can see.
        let args = [outside.into_os_string(), "-rf".into()];
        let anywhere = [OptionOrder::Anywhere];
        let until_operand = [OptionOrder::UntilFirstOperand];
        let both = [OptionOrder::Anywhere, OptionOrder::UntilFirstOperand];
        let run =
            |orders: &[OptionOrder]| checkpoint_for_home("rm", &args, &workspace, &home, orders);

        run(&anywhere).expect("`-rf` is an option: nothing inside is named");
        assert!(run(&until_operand).is_err(), "`-rf` is a file inside");
        assert!(run(&both).is_err(), "either reading is enough to block");
    }
}
