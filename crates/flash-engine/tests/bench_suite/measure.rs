//! What the benchmarks measure with: wall time, process CPU time, resident
//! memory, percentiles, and the one result line each benchmark prints.

use std::env;
use std::fmt::{Display, Write as _};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Read a number from the environment, or use the default.
pub fn env_u64(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(default)
}

/// Read a comma-separated list of numbers from the environment.
pub fn env_list(name: &str, default: &[u64]) -> Vec<u64> {
    let parsed: Vec<u64> = env::var(name)
        .map(|value| {
            value
                .split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default();
    if parsed.is_empty() {
        default.to_vec()
    } else {
        parsed
    }
}

pub fn secs(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64())
}

pub fn millis(duration: Duration) -> String {
    format!("{:.1}", duration.as_secs_f64() * 1000.0)
}

/// A number with `digits` decimals, or `n/a` when it could not be measured.
pub fn num(value: Option<f64>, digits: usize) -> String {
    value.map_or_else(|| "n/a".to_owned(), |v| format!("{v:.digits$}"))
}

pub fn mib_from_kib(kib: Option<u64>) -> String {
    kib.map_or_else(|| "n/a".to_owned(), |k| format!("{:.1}", k as f64 / 1024.0))
}

pub fn mib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

/// Resident set size of this process in KiB, or `None` where it cannot be read.
pub fn rss_kib() -> Option<u64> {
    if let Ok(text) = fs::read_to_string("/proc/self/status") {
        let line = text.lines().find(|line| line.starts_with("VmRSS:"))?;
        return line
            .trim_start_matches("VmRSS:")
            .trim()
            .trim_end_matches("kB")
            .trim()
            .parse()
            .ok();
    }
    ps_column("rss")?.parse().ok()
}

/// CPU seconds (user plus system, all threads) used by this process so far.
pub fn cpu_secs() -> Option<f64> {
    proc_cpu_secs().or_else(ps_cpu_secs)
}

fn proc_cpu_secs() -> Option<f64> {
    let text = fs::read_to_string("/proc/self/stat").ok()?;
    // The command name is in parentheses and may hold spaces; the numbered
    // fields start after the last ")". Fields 14 and 15 are utime and stime.
    let after = text.rsplit_once(')')?.1;
    let fields: Vec<&str> = after.split_whitespace().collect();
    let user: f64 = fields.get(11)?.parse().ok()?;
    let system: f64 = fields.get(12)?.parse().ok()?;
    Some((user + system) / clock_ticks())
}

fn clock_ticks() -> f64 {
    static TICKS: OnceLock<f64> = OnceLock::new();
    *TICKS.get_or_init(|| {
        Command::new("getconf")
            .arg("CLK_TCK")
            .output()
            .ok()
            .and_then(|out| String::from_utf8_lossy(&out.stdout).trim().parse().ok())
            .unwrap_or(100.0)
    })
}

/// `ps` prints CPU time as `[[dd-]hh:]mm:ss[.cc]`.
fn ps_cpu_secs() -> Option<f64> {
    let text = ps_column("time")?;
    let clock = text.split_once('-').map_or(text.as_str(), |(_, rest)| rest);
    clock.split(':').try_fold(0.0, |total, part| {
        part.parse::<f64>().ok().map(|value| total * 60.0 + value)
    })
}

fn ps_column(column: &str) -> Option<String> {
    let output = Command::new("ps")
        .args([
            "-o",
            &format!("{column}="),
            "-p",
            &std::process::id().to_string(),
        ])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// How often to sample memory. `/proc` is cheap to read; `ps` is not.
pub fn sample_interval() -> Duration {
    if Path::new("/proc/self/status").exists() {
        Duration::from_millis(20)
    } else {
        Duration::from_millis(100)
    }
}

/// Memory seen over one stretch of work.
#[derive(Debug, Clone, Copy)]
pub struct RssSpan {
    pub start_kib: Option<u64>,
    pub peak_kib: Option<u64>,
    pub end_kib: Option<u64>,
}

impl RssSpan {
    pub fn peak_delta_kib(&self) -> Option<u64> {
        Some(self.peak_kib?.saturating_sub(self.start_kib?))
    }
}

/// Samples resident memory on a thread until `finish`.
pub struct PeakRss {
    stop: Arc<AtomicBool>,
    join: JoinHandle<u64>,
    start_kib: Option<u64>,
}

impl PeakRss {
    pub fn start(interval: Duration) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let start_kib = rss_kib();
        let flag = Arc::clone(&stop);
        let join = thread::spawn(move || {
            let mut peak = 0;
            while !flag.load(Ordering::Relaxed) {
                peak = peak.max(rss_kib().unwrap_or(0));
                thread::sleep(interval);
            }
            peak.max(rss_kib().unwrap_or(0))
        });
        Self {
            stop,
            join,
            start_kib,
        }
    }

    pub fn finish(self) -> RssSpan {
        self.stop.store(true, Ordering::Relaxed);
        let peak = self.join.join().unwrap_or(0);
        RssSpan {
            start_kib: self.start_kib,
            peak_kib: (peak > 0).then_some(peak),
            end_kib: rss_kib(),
        }
    }
}

/// Wall time, CPU time and memory for one stretch of work.
#[derive(Debug, Clone, Copy)]
pub struct Usage {
    pub wall: Duration,
    pub cpu: Option<f64>,
    pub rss: RssSpan,
}

impl Usage {
    /// CPU seconds per wall second. About 1.0 means one core was busy.
    /// Process CPU time ticks in 10 ms steps, so a short run has no ratio.
    pub fn cpu_util(&self) -> Option<f64> {
        if self.wall < Duration::from_millis(250) {
            return None;
        }
        Some(self.cpu? / self.wall.as_secs_f64())
    }

    pub fn summary(&self) -> String {
        let cpu = self
            .cpu_util()
            .map_or_else(|| "cpu n/a".to_owned(), |util| format!("cpu x{util:.2}"));
        format!(
            "{} s, {cpu}, rss +{} MiB at peak",
            secs(self.wall),
            mib_from_kib(self.rss.peak_delta_kib())
        )
    }
}

/// Run `work` and report what it cost.
pub fn measure<T>(work: impl FnOnce() -> T) -> (T, Usage) {
    let cpu_before = cpu_secs();
    let sampler = PeakRss::start(sample_interval());
    let started = Instant::now();
    let value = work();
    let wall = started.elapsed();
    let rss = sampler.finish();
    let cpu = cpu_secs()
        .zip(cpu_before)
        .map(|(after, before)| after - before);
    (value, Usage { wall, cpu, rss })
}

/// A sorted set of timings.
#[derive(Default)]
pub struct Samples(Vec<Duration>);

impl Samples {
    pub fn push(&mut self, duration: Duration) {
        self.0.push(duration);
        self.0.sort();
    }

    /// Nearest-rank percentile; 0 is the minimum and 100 the maximum.
    pub fn percentile(&self, percent: f64) -> Duration {
        let count = self.0.len();
        if count == 0 {
            return Duration::ZERO;
        }
        let rank = (percent / 100.0 * count as f64).ceil() as usize;
        self.0[rank.saturating_sub(1).min(count - 1)]
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// Say what is about to run, and warn when the numbers cannot mean much.
pub fn banner(name: &str, dir: &Path) {
    println!("== {name} ==");
    println!("   dir {}", dir.display());
    if cfg!(debug_assertions) {
        println!("   WARNING: debug build. Run with --release or the numbers mean nothing.");
    }
}

/// One result line, `BENCH <name> key=value ...`, printed and optionally
/// appended to the file named by `BENCH_OUT`.
pub struct Report {
    line: String,
}

impl Report {
    pub fn new(name: &str) -> Self {
        let cpus = thread::available_parallelism().map_or(0, |n| n.get());
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let mut line = format!("BENCH {name}");
        let _ = write!(
            line,
            " os={}-{} cpus={cpus} profile={profile}",
            env::consts::OS,
            env::consts::ARCH
        );
        Self { line }
    }

    pub fn put(&mut self, key: &str, value: impl Display) -> &mut Self {
        let _ = write!(self.line, " {key}={value}");
        self
    }

    /// Add a whole `Usage` under `prefix`.
    pub fn usage(&mut self, prefix: &str, usage: &Usage) -> &mut Self {
        self.put(&format!("{prefix}_s"), secs(usage.wall));
        if let Some(util) = usage.cpu_util() {
            self.put(&format!("{prefix}_cpu_util"), format!("{util:.2}"));
        }
        self.put(
            &format!("{prefix}_rss_peak_delta_mib"),
            mib_from_kib(usage.rss.peak_delta_kib()),
        )
    }

    pub fn finish(&self) {
        println!("{}", self.line);
        if let Some(path) = env::var_os("BENCH_OUT") {
            let written = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut file| writeln!(file, "{}", self.line));
            if let Err(error) = written {
                println!("   could not append to BENCH_OUT: {error}");
            }
        }
    }
}
