//! A branch switch: many files change at once under a running watcher.
//!
//! Git replaces a changed file by unlinking it and writing a new one, deletes
//! files the other branch lacks, and creates the ones it adds. This does the
//! same, as fast as it can, then times the wait until HEAD holds every change.
//! Run several sizes in one workspace to see where cost stops scaling with
//! the number of changed paths (the watcher falls back to a full scan once
//! too many event paths are pending).

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use flash_engine::ObjectId;

use crate::fixture::{content, dir_rel, file_len, file_rel};
use crate::measure::{PeakRss, Report, env_list, env_u64, mib_from_kib, millis, rss_kib};
use crate::watching::{
    Running, bench_config, blob_in_head, head, snapshot_count, start_running, wait_for,
};

/// A path and the blob HEAD must hold there afterwards; `None` means deleted.
type Expect = (String, Option<ObjectId>);

/// One burst: how many files of each kind change, and which files they are.
struct Plan {
    number: u64,
    cursor: u64,
    modified: u64,
    deleted: u64,
    created: u64,
}

impl Plan {
    fn new(number: u64, cursor: u64, size: u64) -> Self {
        let modified = size * 8 / 10;
        let deleted = size / 10;
        Self {
            number,
            cursor,
            modified,
            deleted,
            created: size - modified - deleted,
        }
    }

    fn size(&self) -> u64 {
        self.modified + self.deleted + self.created
    }

    /// Where the next burst may start taking existing files.
    fn next_cursor(&self) -> u64 {
        self.cursor + self.modified + self.deleted
    }
}

/// What one burst cost.
struct Outcome {
    write_time: Duration,
    to_saved: Duration,
    snapshots: usize,
    rss_delta_kib: Option<u64>,
}

pub fn run() {
    let files = env_u64("BENCH_FILES", 20_000);
    let sizes = env_list("BENCH_BURST_SIZES", &[100, 1_000, 5_000]);
    let config = bench_config();
    let (debounce, max_delay) = (config.debounce, config.max_delay);

    let running = start_running("git checkout burst", files, config);
    println!(
        "   {} files, watching by {}",
        running.fixture.files,
        running.mode()
    );

    // Each burst takes fresh files, so one workspace serves every size.
    let mut cursor = 0;
    for (number, &size) in sizes.iter().enumerate() {
        assert!(size >= 10, "a burst needs at least 10 changes");
        let plan = Plan::new(number as u64, cursor, size);
        assert!(
            plan.next_cursor() <= running.fixture.files,
            "BENCH_FILES is too small for the burst sizes"
        );
        let outcome = run_burst(&running, &plan, max_delay);
        report(&running, &plan, &outcome, debounce);
        cursor = plan.next_cursor();
    }
}

fn run_burst(running: &Running, plan: &Plan, max_delay: Duration) -> Outcome {
    let snapshots_before = snapshot_count(&running.vault);
    let head_before = head(&running.vault);
    let rss_before = rss_kib();
    let sampler = PeakRss::start(Duration::from_millis(20));

    let started = Instant::now();
    let expect = apply_burst(&running.workspace, running.fixture.dirs, plan);
    let write_time = started.elapsed();

    // The newest change of each kind must be in HEAD. Saves cover events in
    // order, so the rest follow; the full check below confirms it.
    let last = [
        plan.modified - 1,
        plan.modified + plan.deleted - 1,
        plan.size() - 1,
    ];
    let newest: Vec<&Expect> = last.iter().map(|&at| &expect[at as usize]).collect();
    wait_for("the burst to be saved", || {
        head(&running.vault) != head_before
            && newest
                .iter()
                .all(|(rel, want)| blob_in_head(&running.vault, rel) == *want)
    });
    let to_saved = started.elapsed();
    let rss = sampler.finish();

    // Let any follow-up save land, then check every change, not just the newest.
    thread::sleep((max_delay * 3).max(Duration::from_millis(1500)));
    let wrong = expect
        .iter()
        .filter(|(rel, want)| blob_in_head(&running.vault, rel) != *want)
        .count();
    assert_eq!(
        wrong,
        0,
        "{wrong} of {} changes missing from HEAD",
        plan.size()
    );

    Outcome {
        write_time,
        to_saved,
        snapshots: snapshot_count(&running.vault) - snapshots_before,
        rss_delta_kib: rss
            .peak_kib
            .zip(rss_before)
            .map(|(peak, before)| peak.saturating_sub(before)),
    }
}

fn report(running: &Running, plan: &Plan, outcome: &Outcome, debounce: Duration) {
    println!(
        "   {:>6} changes: written in {} ms, saved {} ms after the first write, {} snapshot(s), rss +{} MiB",
        plan.size(),
        millis(outcome.write_time),
        millis(outcome.to_saved),
        outcome.snapshots,
        mib_from_kib(outcome.rss_delta_kib)
    );
    let mut line = Report::new("checkout_burst");
    line.put("files", running.fixture.files)
        .put("changes", plan.size())
        .put("modified", plan.modified)
        .put("deleted", plan.deleted)
        .put("created", plan.created)
        .put("debounce_ms", millis(debounce))
        .put("watch_mode", running.mode())
        .put("write_ms", millis(outcome.write_time))
        .put("saved_after_first_write_ms", millis(outcome.to_saved))
        .put(
            "saved_after_last_write_ms",
            millis(outcome.to_saved.saturating_sub(outcome.write_time)),
        )
        .put("snapshots", outcome.snapshots)
        .put("rss_peak_delta_mib", mib_from_kib(outcome.rss_delta_kib));
    line.finish();
}

/// Change the workspace the way a checkout would; return what HEAD must hold
/// afterwards, modified files first, then deleted, then created.
fn apply_burst(root: &Path, dirs: u64, plan: &Plan) -> Vec<Expect> {
    let mut expect = Vec::new();
    let mut touched = 0u64;
    // Git also rewrites its index as it goes. The watcher skips `.git`.
    let mut note_git_activity = || {
        touched += 1;
        if touched.is_multiple_of(100) {
            let _ = fs::write(root.join(".git/index"), touched.to_le_bytes());
        }
    };
    for step in 0..plan.modified {
        let index = plan.cursor + step;
        let rel = file_rel(index);
        let body = content(50_000_000 + plan.number * 1_000_000 + step, file_len(index));
        let path = root.join(&rel);
        fs::remove_file(&path).expect("unlink before rewrite");
        fs::write(&path, &body).expect("rewrite file");
        expect.push((rel, Some(ObjectId::from_content(&body))));
        note_git_activity();
    }
    for step in 0..plan.deleted {
        let rel = file_rel(plan.cursor + plan.modified + step);
        fs::remove_file(root.join(&rel)).expect("delete file");
        expect.push((rel, None));
        note_git_activity();
    }
    for step in 0..plan.created {
        let rel = format!(
            "{}/new{}_{step}.dat",
            dir_rel(step * 13 % dirs),
            plan.number
        );
        let body = content(90_000_000 + plan.number * 1_000_000 + step, 2048);
        fs::write(root.join(&rel), &body).expect("create file");
        expect.push((rel, Some(ObjectId::from_content(&body))));
        note_git_activity();
    }
    expect
}
