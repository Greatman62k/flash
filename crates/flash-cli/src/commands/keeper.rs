//! `flash keeper`: a second copy of snapshots, held by another user.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Subcommand;
use flash_engine::{ObjectId, SnapshotKind, Vault, checkpoint, restore_to_new_dir};
use flash_keeper::{Client, Store, listen, serve};

use crate::json;
use crate::keeper_sync;
use crate::output::Printer;
use crate::project;
use crate::trust;

#[derive(Debug, Subcommand)]
pub enum KeeperAction {
    /// Run the keeper. Start it as a user other than the one it protects.
    Serve {
        #[arg(long)]
        socket: PathBuf,
        #[arg(long)]
        store: PathBuf,
        /// The only user id that will be answered.
        #[arg(long)]
        uid: u32,
        #[arg(long, default_value_t = 10)]
        quota_gb: u64,
    },
    /// Save this project now and copy the snapshot to the keeper.
    Push {
        #[arg(long)]
        socket: PathBuf,
    },
    /// List what the keeper holds: id, time received (Unix seconds), project.
    List {
        #[arg(long)]
        socket: PathBuf,
    },
    /// Restore a kept snapshot into a new or empty directory.
    Restore {
        /// The full id, from `flash keeper list`.
        id: String,
        #[arg(long)]
        to: PathBuf,
        #[arg(long)]
        socket: PathBuf,
    },
}

pub fn run(action: &KeeperAction) -> u8 {
    match run_keeper(action) {
        Ok(()) => 0,
        Err(error) => json::emit_error(false, &error),
    }
}

fn run_keeper(action: &KeeperAction) -> Result<()> {
    match action {
        KeeperAction::Serve {
            socket,
            store,
            uid,
            quota_gb,
        } => {
            let store = Store::open(store, quota_gb.saturating_mul(1 << 30))?;
            serve(&listen(socket)?, store, *uid)
        }
        KeeperAction::Push { socket } => push(socket),
        KeeperAction::List { socket } => {
            let lines = Client::connect(socket, false)?.list()?;
            Printer::new().line(format_args!("{}", lines.trim_end()))?;
            Ok(())
        }
        KeeperAction::Restore { id, to, socket } => restore(socket, ObjectId::from_hex(id)?, to),
    }
}

fn push(socket: &Path) -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?)
        .with_context(|| super::not_protected::message(&home, &workspace))?;
    // Check first: with no keeper there is no reason to scan the project. The
    // connection is not held, since the keeper drops one that stays idle.
    drop(Client::connect(socket, false)?);
    keeper_sync::configure(vault.root(), socket)?;
    let id = checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Manual,
        Some("keeper".into()),
    )?;
    let _pin = vault.pin_snapshot(id)?;
    Client::connect(socket, false)?.push(&vault, id, &workspace)?;
    keeper_sync::note_success(vault.root(), id, socket)?;
    Printer::new().line(format_args!(
        "flash: the keeper holds {id}; automatic copies are enabled for this project"
    ))?;
    Ok(())
}

/// Needs no Flash home: after a wipe there may be none.
fn restore(socket: &Path, id: ObjectId, to: &Path) -> Result<()> {
    let scratch = working_folder(to)?;
    // Fails if it exists, so only a folder made here is removed below.
    std::fs::create_dir(&scratch)
        .with_context(|| format!("create working folder {}", scratch.display()))?;
    let outcome = fetch_into(socket, id, &scratch, to);
    std::fs::remove_dir_all(&scratch).context("remove working folder")?;
    outcome?;
    Printer::new().line(format_args!("flash: restored {id} into {}", to.display()))?;
    Ok(())
}

/// A sibling of `to`, never inside it, however `to` is spelled.
fn working_folder(to: &Path) -> Result<PathBuf> {
    let full: PathBuf = std::path::absolute(to)?.components().collect();
    let mut name = full
        .file_name()
        .with_context(|| format!("cannot restore into {}", to.display()))?
        .to_owned();
    name.push(".flash-fetch");
    Ok(full.with_file_name(name))
}

fn fetch_into(socket: &Path, id: ObjectId, scratch: &Path, to: &Path) -> Result<()> {
    let vault = Vault::create(scratch)?;
    Client::connect(socket, false)?.fetch(id, &vault)?;
    restore_to_new_dir(&vault, id, to)?;
    Ok(())
}
