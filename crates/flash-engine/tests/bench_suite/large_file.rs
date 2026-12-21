//! One big file: what it costs to protect, and what a small edit costs after.
//!
//! Needs about three times the file's size in free disk: the file, its copy in
//! the vault, and a second copy once a small edit makes the file differ.
//! If the vault grows by roughly the whole file for a 4 KiB edit, the file is
//! stored whole each time; a chunked store would grow by a few chunks.
//!
//! Also reports whether the timeline's default size cutoff would leave this
//! file unprotected, since the watcher never sees files over the cutoff.

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::thread;

use flash_engine::vault::Vault;
use flash_engine::watch::WatchConfig;
use flash_engine::{ScanPolicy, SnapshotKind, checkpoint, scan_workspace_report};

use crate::fixture::{RACY_WAIT, bench_root, content, dir_bytes};
use crate::measure::{Report, Usage, banner, env_u64, measure, mib, num};

const MIB: u64 = 1024 * 1024;
const CHUNK: u64 = 8 * MIB;

/// What the three checkpoints cost and what they left in the vault.
struct Results {
    size_mib: u64,
    first: Usage,
    unchanged: Usage,
    edited: Usage,
    /// Vault (apparent, allocated) bytes after the first checkpoint.
    after_first: (u64, u64),
    /// How much the vault grew for the edit, same two measures.
    growth: (u64, u64),
    cutoff: u64,
    skipped: bool,
}

pub fn run() {
    let size_mib = env_u64("BENCH_LARGE_MB", 1024);
    let temp = bench_root();
    banner("one large file", temp.path());
    let workspace = temp.path().join("ws");
    fs::create_dir_all(&workspace).expect("create workspace");
    let big = workspace.join("big.bin");
    println!("   writing {size_mib} MiB ...");
    write_large(&big, size_mib * MIB);
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    thread::sleep(RACY_WAIT);

    let checkpoint_now = || {
        checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint");
    };
    let ((), first) = measure(checkpoint_now);
    let after_first = dir_bytes(vault.root());
    let ((), unchanged) = measure(checkpoint_now);

    edit_in_the_middle(&big, size_mib * MIB);
    thread::sleep(RACY_WAIT);
    let ((), edited) = measure(checkpoint_now);
    let after_edit = dir_bytes(vault.root());

    let cutoff = WatchConfig::default().max_timeline_bytes;
    report(&Results {
        size_mib,
        first,
        unchanged,
        edited,
        after_first,
        growth: (
            after_edit.0.saturating_sub(after_first.0),
            after_edit.1.saturating_sub(after_first.1),
        ),
        cutoff,
        skipped: timeline_skips(&workspace, cutoff),
    });
}

fn report(results: &Results) {
    println!("   first checkpoint:     {}", results.first.summary());
    println!("   unchanged checkpoint: {}", results.unchanged.summary());
    println!("   after a 4 KiB edit:   {}", results.edited.summary());
    println!(
        "   vault grew {} MiB apparent, {} MiB allocated for the edit",
        mib(results.growth.0),
        mib(results.growth.1)
    );
    println!(
        "   timeline cutoff {}: file is {}",
        if results.cutoff == u64::MAX {
            "none".to_string()
        } else {
            format!("{} MiB", mib(results.cutoff))
        },
        if results.skipped { "SKIPPED" } else { "kept" }
    );

    let file_bytes = (results.size_mib * MIB) as f64;
    let peak_pct = results
        .first
        .rss
        .peak_delta_kib()
        .map(|kib| kib as f64 * 1024.0 / file_bytes * 100.0);
    let mut line = Report::new("large_file");
    line.put("size_mib", results.size_mib)
        .usage("first", &results.first)
        .put(
            "first_mib_per_s",
            format!(
                "{:.1}",
                results.size_mib as f64 / results.first.wall.as_secs_f64()
            ),
        )
        .put("first_rss_peak_pct_of_file", num(peak_pct, 1))
        .usage("unchanged", &results.unchanged)
        .usage("edit", &results.edited)
        .put("vault_after_first_apparent_mib", mib(results.after_first.0))
        .put(
            "vault_after_first_allocated_mib",
            mib(results.after_first.1),
        )
        .put("edit_vault_growth_apparent_mib", mib(results.growth.0))
        .put("edit_vault_growth_allocated_mib", mib(results.growth.1))
        .put(
            "timeline_cutoff_mib",
            if results.cutoff == u64::MAX {
                "none".to_string()
            } else {
                mib(results.cutoff)
            },
        )
        .put("timeline_skips_file", results.skipped);
    line.finish();
}

/// Write `len` bytes in 8 MiB pieces so the fixture itself stays small in memory.
fn write_large(path: &Path, len: u64) {
    let mut file = File::create(path).expect("create large file");
    let mut written = 0;
    let mut piece = 0;
    while written < len {
        let take = CHUNK.min(len - written);
        file.write_all(&content(7_000_000 + piece, take as usize))
            .expect("write large file");
        written += take;
        piece += 1;
    }
    file.sync_all().expect("sync large file");
}

/// Overwrite 4 KiB in the middle of the file, as a database or disk image would.
fn edit_in_the_middle(path: &Path, len: u64) {
    let mut file = OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open large file");
    file.seek(SeekFrom::Start(len / 2)).expect("seek");
    file.write_all(&content(8_000_000, 4096)).expect("edit");
    file.sync_all().expect("sync edit");
}

/// Would a timeline scan with the default cutoff leave the workspace's files out?
fn timeline_skips(workspace: &Path, cutoff: u64) -> bool {
    let policy = ScanPolicy {
        max_file_bytes: (cutoff != u64::MAX).then_some(cutoff),
        ..ScanPolicy::checkpoint()
    };
    !scan_workspace_report(workspace, &policy)
        .expect("scan with cutoff")
        .skipped_files
        .is_empty()
}
