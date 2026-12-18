//! How long one edit takes to reach the vault.
//!
//! A watcher runs on a workspace. Each round rewrites one file and times
//! the wait until HEAD holds a tree with the new content. Rounds are spaced
//! out so each edit meets a quiet watcher with a warm stat cache.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use flash_engine::ObjectId;
use flash_engine::vault::Vault;

use crate::fixture::{content, file_len, file_rel};
use crate::measure::{Report, Samples, env_u64, millis, secs};
use crate::watching::{bench_config, blob_in_head, head, start_running, timeout};

pub fn run() {
    let files = env_u64("BENCH_FILES", 20_000);
    let edits = env_u64("BENCH_EDITS", 20);
    let gap = Duration::from_millis(env_u64("BENCH_EDIT_GAP_MS", 1300));
    let config = bench_config();
    let debounce = config.debounce;

    let running = start_running("single edit latency", files, config);
    println!(
        "   {} files, first snapshot {} s, watching by {}",
        running.fixture.files,
        secs(running.first_snapshot),
        running.mode()
    );

    let mut latencies = Samples::default();
    for round in 0..edits {
        let index = round * 7919 % files;
        let rel = file_rel(index);
        let body = content(10_000_000 + round, file_len(index));
        let wanted = ObjectId::from_content(&body);

        let before = head(&running.vault);
        let started = Instant::now();
        fs::write(running.workspace.join(&rel), &body).expect("edit file");
        let latency = wait_until_saved(&running.vault, &rel, wanted, before, started);
        println!("   edit {round:>3}: {} ms", millis(latency));
        latencies.push(latency);
        thread::sleep(gap);
    }

    let (min, p50, p95, max) = (
        latencies.percentile(0.0),
        latencies.percentile(50.0),
        latencies.percentile(95.0),
        latencies.percentile(100.0),
    );
    println!(
        "   min {} / p50 {} / p95 {} / max {} ms (debounce {} ms)",
        millis(min),
        millis(p50),
        millis(p95),
        millis(max),
        millis(debounce)
    );

    let mut line = Report::new("edit_latency");
    line.put("files", files)
        .put("edits", latencies.len())
        .put("gap_ms", gap.as_millis())
        .put("debounce_ms", millis(debounce))
        .put("watch_mode", running.mode())
        .put("first_snapshot_s", secs(running.first_snapshot))
        .put("min_ms", millis(min))
        .put("p50_ms", millis(p50))
        .put("p95_ms", millis(p95))
        .put("max_ms", millis(max));
    line.finish();
}

/// Wait until HEAD's tree holds `wanted` at `rel`. A save that caught the
/// file half written moves HEAD without matching, and the wait goes on.
fn wait_until_saved(
    vault: &Vault,
    rel: &str,
    wanted: ObjectId,
    before: Option<ObjectId>,
    started: Instant,
) -> Duration {
    let mut seen = before;
    loop {
        let now = head(vault);
        if now != seen {
            seen = now;
            if blob_in_head(vault, rel) == Some(wanted) {
                return started.elapsed();
            }
        }
        assert!(
            started.elapsed() < timeout(),
            "edit to {rel} was never saved"
        );
        thread::sleep(Duration::from_millis(1));
    }
}
