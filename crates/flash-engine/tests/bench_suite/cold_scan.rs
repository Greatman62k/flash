//! The first full scan of a big workspace, and what a second one costs.
//!
//! Three phases on one fixture:
//!   scan       walk and stat only, no hashing, no vault writes
//!   cold       a full checkpoint into an empty vault: scan, hash, store
//!   unchanged  the same checkpoint again, nothing changed, stat cache warm

use std::thread;

use flash_engine::vault::Vault;
use flash_engine::{EntryKind, ScanPolicy, SnapshotKind, checkpoint, scan_workspace_report};

use crate::fixture::{Fixture, RACY_WAIT, bench_root, build_workspace, dir_bytes};
use crate::measure::{Report, Usage, banner, env_u64, measure, mib};

/// What the three phases cost.
struct Phases {
    scan: Usage,
    cold: Usage,
    unchanged: Usage,
    vault_apparent: u64,
    vault_allocated: u64,
}

pub fn run() {
    let files = env_u64("BENCH_FILES", 100_000);
    let temp = bench_root();
    banner("cold scan", temp.path());
    let workspace = temp.path().join("ws");

    println!("   building {files} files ...");
    let fixture = build_workspace(&workspace, files);
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    println!(
        "   {} files in {} directories, {} MiB",
        fixture.files,
        fixture.dirs,
        mib(fixture.bytes)
    );
    // Let timestamps age past the racy window, as they would for a real watcher.
    thread::sleep(RACY_WAIT);

    let (report, scan) = measure(|| {
        scan_workspace_report(&workspace, &ScanPolicy::checkpoint()).expect("scan workspace")
    });
    let scanned = report
        .entries
        .iter()
        .filter(|entry| matches!(entry.kind(), EntryKind::File | EntryKind::ExecutableFile))
        .count() as u64;
    assert_eq!(scanned, files, "the scan missed files");
    drop(report);

    let checkpoint_now = || {
        checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint");
    };
    let ((), cold) = measure(checkpoint_now);
    let (vault_apparent, vault_allocated) = dir_bytes(vault.root());
    let ((), unchanged) = measure(checkpoint_now);

    report_phases(
        &fixture,
        &Phases {
            scan,
            cold,
            unchanged,
            vault_apparent,
            vault_allocated,
        },
    );
}

fn report_phases(fixture: &Fixture, phases: &Phases) {
    let files = fixture.files as f64;
    let rate = |usage: &Usage| files / usage.wall.as_secs_f64();
    println!("   scan only:  {}", phases.scan.summary());
    println!("   cold:       {}", phases.cold.summary());
    println!("   unchanged:  {}", phases.unchanged.summary());
    println!(
        "   rates: scan {:.0} files/s, cold {:.0} files/s, unchanged {:.0} files/s",
        rate(&phases.scan),
        rate(&phases.cold),
        rate(&phases.unchanged)
    );
    println!(
        "   vault: {} MiB apparent, {} MiB allocated",
        mib(phases.vault_apparent),
        mib(phases.vault_allocated)
    );

    let cold_mib_per_s = fixture.bytes as f64 / (1024.0 * 1024.0) / phases.cold.wall.as_secs_f64();
    let mut line = Report::new("cold_scan");
    line.put("files", fixture.files)
        .put("dirs", fixture.dirs)
        .put("source_mib", mib(fixture.bytes))
        .usage("scan", &phases.scan)
        .usage("cold", &phases.cold)
        .usage("unchanged", &phases.unchanged)
        .put("cold_files_per_s", format!("{:.0}", rate(&phases.cold)))
        .put("cold_mib_per_s", format!("{cold_mib_per_s:.1}"))
        .put("vault_apparent_mib", mib(phases.vault_apparent))
        .put("vault_allocated_mib", mib(phases.vault_allocated));
    line.finish();
}
