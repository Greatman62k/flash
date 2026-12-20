//! What a paired checkpoint costs, end to end, through the real binary and a
//! real Git.
//!
//! A guarded command in a linked worktree checkpoints two vaults (the
//! worktree's and the main repository's), snapshots the refs and writes the
//! pair record. This compares it with the same command in a plain repository,
//! which checkpoints one vault, and with plain Git for the command's own cost.
//! If the paired number is far above twice the plain one, the main repository's
//! half is the place to look (narrowing the partner snapshot).
//!
//! `#[ignore]`d, so `make test` never runs it; `make bench` does. It lives here
//! and not in `flash-engine`'s `bench_suite` because the paired path is in this
//! crate.
//!
//! ```text
//! cargo test --release -p flash-cli --test bench_paired -- --ignored --nocapture
//! ```
//!
//! Prints one `BENCH paired_checkpoint key=value ...` line; `BENCH_OUT=file`
//! appends it to a file. Sizes are set by environment variables, listed in
//! `docs/BENCH.md`. Fixtures go in the system temp dir: set `TMPDIR` to the
//! disk you want to measure, because `/tmp` is a RAM disk on many systems and
//! hides the cost of fsync.

#![cfg(unix)]
#![forbid(unsafe_code)]

mod common;

use std::env;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use flash_cli::pair;
use flash_engine::{history, latest_guard_snapshot};

use common::linked::{linked, vault_of};
use common::{Machine, assert_success, git, machine};

/// Sleep after writing files so their timestamps are past the racy window, as
/// they would be for a real watcher.
const RACY_WAIT: Duration = Duration::from_millis(1300);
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

/// Rewrite the first `count` files, as an edit a command is about to discard.
fn modify(repo: &Path, count: u64, round: u64) {
    for index in 0..count {
        let path = repo
            .join(format!("d{}", index / FILES_PER_DIR))
            .join(format!("f{index}.txt"));
        fs::write(path, format!("round {round} file {index}\n")).expect("modify file");
    }
}

/// `reset --hard` through the guard, from `dir`.
fn guarded(m: &Machine, dir: &Path) -> Duration {
    let start = Instant::now();
    let output = m.guard_in(dir, &["reset", "--hard"]);
    let elapsed = start.elapsed();
    assert_success(&output);
    elapsed
}

/// The same command in plain Git, for what Git itself costs.
fn plain_git(dir: &Path) -> Duration {
    let start = Instant::now();
    git(dir, &["reset", "--hard"]);
    start.elapsed()
}

/// `iters` rounds: modify files in `dir`, then time `run`.
fn rounds(iters: u64, modified: u64, dir: &Path, run: impl Fn() -> Duration) -> Vec<Duration> {
    (0..iters)
        .map(|round| {
            modify(dir, modified, round);
            run()
        })
        .collect()
}

fn ms(duration: Duration) -> String {
    format!("{:.1}", duration.as_secs_f64() * 1000.0)
}

fn median(samples: &mut [Duration]) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

fn max(samples: &[Duration]) -> Duration {
    samples.iter().copied().max().unwrap_or_default()
}

/// Bytes of the files under `path`.
fn dir_bytes(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let meta = fs::symlink_metadata(entry.path()).ok()?;
            Some(if meta.is_dir() {
                dir_bytes(&entry.path())
            } else {
                meta.len()
            })
        })
        .sum()
}

fn mib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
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

/// What one run measured.
struct Results {
    files: u64,
    modified: u64,
    iters: u64,
    main_cold: Duration,
    paired_cold: Duration,
    git_only: Vec<Duration>,
    plain: Vec<Duration>,
    paired: Vec<Duration>,
    /// Snapshots and bytes of the main repository's vault and the worktree's.
    main_vault: (usize, u64),
    worktree_vault: (usize, u64),
}

impl Results {
    /// The `BENCH paired_checkpoint key=value ...` line.
    fn line(&mut self) -> String {
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let cpus = thread::available_parallelism().map_or(0, |n| n.get());
        let (plain_p50, paired_p50) = (median(&mut self.plain), median(&mut self.paired));
        let ratio = paired_p50.as_secs_f64() / plain_p50.as_secs_f64().max(f64::EPSILON);
        let mut line = format!(
            "BENCH paired_checkpoint os={}-{} cpus={cpus} profile={profile}",
            env::consts::OS,
            env::consts::ARCH
        );
        let _ = write!(
            line,
            " files={} modified={} iters={}",
            self.files, self.modified, self.iters
        );
        let _ = write!(
            line,
            " main_cold_ms={} paired_cold_ms={}",
            ms(self.main_cold),
            ms(self.paired_cold)
        );
        let _ = write!(
            line,
            " git_p50_ms={} plain_p50_ms={} plain_max_ms={} paired_p50_ms={} paired_max_ms={}",
            ms(median(&mut self.git_only)),
            ms(plain_p50),
            ms(max(&self.plain)),
            ms(paired_p50),
            ms(max(&self.paired))
        );
        let _ = write!(line, " paired_over_plain={ratio:.2}");
        let _ = write!(
            line,
            " main_snapshots={} worktree_snapshots={} main_vault_mib={} worktree_vault_mib={}",
            self.main_vault.0,
            self.worktree_vault.0,
            mib(self.main_vault.1),
            mib(self.worktree_vault.1)
        );
        line
    }
}

/// The worktree's newest guard snapshot is half of a pair.
fn assert_paired(m: &Machine, wt: &Path) {
    let vault = vault_of(m, wt);
    let latest = latest_guard_snapshot(&vault)
        .expect("history")
        .expect("guard snapshot");
    let label = vault.read_snapshot(latest).expect("snapshot").label;
    assert!(
        label.is_some_and(|label| label.ends_with(pair::PAIRED_SUFFIX)),
        "the worktree's checkpoint was not paired"
    );
}

fn vault_size(m: &Machine, workspace: &Path) -> (usize, u64) {
    let vault = vault_of(m, workspace);
    let snapshots = history(&vault).expect("history").len();
    (snapshots, dir_bytes(vault.root()))
}

#[test]
#[ignore]
fn bench_paired_checkpoint() {
    let files = env_u64("BENCH_FILES", 20_000);
    let modified = env_u64("BENCH_MODIFIED", 10).min(files);
    let iters = env_u64("BENCH_ITERS", 5).max(1);
    println!("== paired checkpoint ==");
    if cfg!(debug_assertions) {
        println!("   WARNING: debug build. Run with --release or the numbers mean nothing.");
    }
    let m = machine();
    println!("   building {files} files in the main repository ...");
    populate(&m.workspace, files);
    thread::sleep(RACY_WAIT);

    // First guarded command in each checkout: an empty vault, so a full scan.
    let main_cold = guarded(&m, &m.workspace);
    let wt = linked(&m, "bench");
    thread::sleep(RACY_WAIT);
    let paired_cold = guarded(&m, &wt);

    let plain = rounds(iters, modified, &m.workspace, || guarded(&m, &m.workspace));
    let paired = rounds(iters, modified, &wt, || guarded(&m, &wt));
    let git_only = rounds(iters, modified, &m.workspace, || plain_git(&m.workspace));
    assert_paired(&m, &wt);

    let mut results = Results {
        files,
        modified,
        iters,
        main_cold,
        paired_cold,
        git_only,
        plain,
        paired,
        main_vault: vault_size(&m, &m.workspace),
        worktree_vault: vault_size(&m, &wt),
    };
    let line = results.line();
    println!("{line}");
    append_to_bench_out(&line);
}
