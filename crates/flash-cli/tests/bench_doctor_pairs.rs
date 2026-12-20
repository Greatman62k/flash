//! What `flash doctor`'s `Worktree pairs` row and the garbage collector's
//! partner scan cost when a Flash home holds thousands of pair records.
//!
//! Both read every record and ask, for each, whether its worktree snapshot is
//! still in its vault; the doctor also asks whether the partner snapshot is
//! still in the main vault. Opening a vault walks the whole of it, so the cost
//! of doing that per record grows with records times objects. This measures it
//! in-process (the row alone, and `partner_snapshots_for`) and through the
//! real binary (`flash doctor`), at several record counts.
//!
//! `#[ignore]`d, so `make test` never runs it; `make bench` does.
//!
//! ```text
//! cargo test --release -p flash-cli --test bench_doctor_pairs -- --ignored --nocapture
//! ```
//!
//! Prints one `BENCH doctor_pairs key=value ...` line per record count;
//! `BENCH_OUT=file` appends them to a file. `BENCH_FILES` sets the size of the
//! repository (and so of both vaults), `BENCH_RECORDS` the largest record
//! count. Fixtures go where `TMPDIR` points.
//!
//! One record is real: a guarded command in a linked worktree. The rest copy
//! it under other worktree snapshot ids, each backed by an empty object file,
//! so every record passes the "snapshot still exists" test and takes the
//! longest path through the check.

#![cfg(unix)]
#![forbid(unsafe_code)]

mod common;

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use flash_cli::pair::{self, PairRecord};
use flash_cli::setup::DoctorReport;
use flash_engine::{ObjectId, ObjectKind, latest_guard_snapshot};

use common::linked::{commit_file, linked, vault_of};
use common::{Machine, assert_success, git, machine};

const FILES_PER_DIR: u64 = 100;

fn env_u64(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(default)
}

/// Commit `files` small files, 100 to a directory.
fn populate(repo: &Path, files: u64) {
    for index in 0..files {
        let dir = repo.join(format!("d{}", index / FILES_PER_DIR));
        fs::create_dir_all(&dir).expect("create directory");
        let body = format!("file {index}\n").repeat(100);
        fs::write(dir.join(format!("f{index}.txt")), body).expect("write file");
    }
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-m", "bench files"]);
}

/// The one real record: a guarded command in a linked worktree.
fn real_record(m: &Machine) -> (std::path::PathBuf, PairRecord) {
    let worktree = linked(m, "feat");
    commit_file(&worktree, "f.txt", "feature work");
    assert_success(&m.guard_in(&worktree, &["reset", "--hard", "HEAD~1"]));
    let vault = vault_of(m, &worktree);
    let guard = latest_guard_snapshot(&vault)
        .expect("history")
        .expect("guard snapshot");
    let record = pair::read(vault.root(), guard)
        .expect("read record")
        .expect("a pair record");
    (worktree, record)
}

/// Add records until `count` exist. Ids are numbered from 1, never real ones.
fn grow_to(m: &Machine, worktree: &Path, real: &PairRecord, have: &mut u64, count: u64) {
    let vault = vault_of(m, worktree);
    while *have < count {
        let id = ObjectId::from_hex(&format!("{:064x}", *have + 1)).expect("fake id");
        fs::write(vault.object_path(ObjectKind::Snapshot, id), b"").expect("fake snapshot");
        let mut record = real.clone();
        record.worktree_snapshot = id;
        pair::write(vault.root(), &record).expect("write record");
        *have += 1;
    }
}

fn files_under(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => files_under(&entry.path()),
            _ => 1,
        })
        .sum()
}

fn ms(duration: Duration) -> String {
    format!("{:.1}", duration.as_secs_f64() * 1000.0)
}

/// The `Worktree pairs` row alone, in-process. It must come out `ok`: a
/// warning would mean a record was read differently from how it was made.
fn row(home: &Path) -> Duration {
    let mut report = DoctorReport {
        checks: Vec::new(),
        problems: Vec::new(),
        warnings: Vec::new(),
    };
    let start = Instant::now();
    pair::add_to_report(&mut report, home);
    let elapsed = start.elapsed();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(report.checks.len(), 1, "the Worktree pairs row");
    elapsed
}

/// What garbage collection of the main vault asks for.
fn partners(m: &Machine) -> Duration {
    let start = Instant::now();
    let kept = pair::partner_snapshots_for(&m.home, &m.vault_root()).expect("partner scan");
    let elapsed = start.elapsed();
    assert_eq!(kept.len(), 1, "every record names the same partner");
    elapsed
}

fn doctor(m: &Machine) -> Duration {
    let start = Instant::now();
    let _ = m.flash_in(&m.workspace, "none", &["doctor", "--json"]);
    start.elapsed()
}

fn append_to_bench_out(line: &str) {
    let Some(path) = env::var_os("BENCH_OUT") else {
        return;
    };
    let written = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{line}"));
    if let Err(error) = written {
        println!("   could not append to BENCH_OUT: {error}");
    }
}

#[test]
#[ignore = "benchmark: run with `make bench`"]
fn doctor_pairs_cost() {
    let files = env_u64("BENCH_FILES", 2_000);
    let largest = env_u64("BENCH_RECORDS", 2_000).max(1);
    let m = machine();
    populate(&m.workspace, files);
    let (worktree, real) = real_record(&m);
    let objects = files_under(&m.vault_root().join("objects"));

    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let cpus = thread::available_parallelism().map_or(0, |n| n.get());
    let mut have = 1;
    let mut counts = vec![1, largest / 4, largest];
    counts.retain(|count| *count >= 1);
    counts.dedup();
    for count in counts {
        grow_to(&m, &worktree, &real, &mut have, count);
        let line = format!(
            "BENCH doctor_pairs os={}-{} cpus={cpus} profile={profile} files={files} \
             main_vault_objects={objects} records={have} row_ms={} partners_ms={} doctor_ms={}",
            env::consts::OS,
            env::consts::ARCH,
            ms(row(&m.home)),
            ms(partners(&m)),
            ms(doctor(&m)),
        );
        println!("{line}");
        append_to_bench_out(&line);
    }
}
