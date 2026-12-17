use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use flash_engine::{Vault, project_status};

use crate::project;

pub fn run() -> u8 {
    match run_status() {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_status() -> Result<bool> {
    let current = std::env::current_dir().context("read current directory")?;
    let workspace = project::find_workspace(&current)?;
    let home = project::flash_home()?;
    let vault_root = project::vault_path(&home, &workspace)?;
    if !vault_root.is_dir() {
        println!("flash: not protected: no vault for {}", workspace.display());
        return Ok(false);
    }
    let vault = Vault::open(&vault_root)?;
    let status = project_status(&vault, current_ms(), 5_000)?;
    if status.protected {
        println!("flash: protected");
    } else {
        println!(
            "flash: not protected: {}",
            status.reason.as_deref().unwrap_or("unknown")
        );
    }
    match status.last_snapshot_ms {
        Some(last) => println!("  last snapshot: {last} ms"),
        None => println!("  last snapshot: none"),
    }
    println!("  protection lag: {:.1}s", status.lag_ms as f64 / 1000.0);
    println!("  disk used: {} MiB", status.disk_bytes / (1024 * 1024));
    println!("  disk free: {} MiB", status.free_bytes / (1024 * 1024));
    if status.skipped_files.is_empty() {
        println!("  skipped files: none");
    } else {
        println!("  skipped files: {}", status.skipped_files.len());
        for path in &status.skipped_files {
            println!("    {}", path.display());
        }
    }
    Ok(status.protected)
}

fn current_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}
