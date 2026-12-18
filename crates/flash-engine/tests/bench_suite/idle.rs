//! What a watcher costs while nothing happens, and what it costs to start.
//!
//! Uses the engine's default settings on purpose: this is the number a user
//! pays all day. The harness only sleeps and reads the status file a few
//! times a second, so the process CPU is the watcher's.
//!
//! Also times the two ways a watcher starts: cold, into an empty vault (a full
//! scan that hashes everything), and warm, restarted on the same vault with
//! its stat cache saved (a full scan that mostly only stats).
//! The warm number is also what each periodic full rescan costs.

use std::thread;
use std::time::{Duration, Instant};

use flash_engine::vault::Vault;
use flash_engine::watch::WatchConfig;

use crate::measure::{PeakRss, Report, RssSpan, cpu_secs, env_u64, mib_from_kib, num, secs};
use crate::watching::{last_check_ms, snapshot_count, start_running};

/// What the watcher cost over the idle window.
struct Idle {
    window: Duration,
    cpu_pct: Option<f64>,
    rss: RssSpan,
    snapshots: usize,
    checks_seen: u32,
}

pub fn run() {
    let files = env_u64("BENCH_FILES", 20_000);
    let window = Duration::from_secs(env_u64("BENCH_IDLE_SECS", 30));

    let mut running = start_running("idle", files, WatchConfig::default());
    let startup_cpu = running.startup_cpu;
    println!(
        "   {} files, watching by {}",
        running.fixture.files,
        running.mode()
    );
    println!(
        "   cold start: first snapshot after {} s, {} cpu s",
        secs(running.first_snapshot),
        num(startup_cpu, 2)
    );

    let idle = watch_idle(&running.vault, window);
    println!(
        "   idle {} s: cpu {} %, rss {} -> {} MiB (peak {}), {} snapshot(s), {} check(s) seen",
        secs(idle.window),
        num(idle.cpu_pct, 3),
        mib_from_kib(idle.rss.start_kib),
        mib_from_kib(idle.rss.end_kib),
        mib_from_kib(idle.rss.peak_kib),
        idle.snapshots,
        idle.checks_seen
    );

    let cpu_before = cpu_secs();
    let warm = running.restart(WatchConfig::default());
    let warm_cpu = cpu_secs().zip(cpu_before).map(|(end, start)| end - start);
    println!(
        "   warm restart: first check done after {} s, {} cpu s",
        secs(warm),
        num(warm_cpu, 2)
    );

    let mut line = Report::new("idle");
    line.put("files", running.fixture.files)
        .put("watch_mode", running.mode())
        .put("window_s", secs(idle.window))
        .put("idle_cpu_pct", num(idle.cpu_pct, 3))
        .put("idle_rss_start_mib", mib_from_kib(idle.rss.start_kib))
        .put("idle_rss_end_mib", mib_from_kib(idle.rss.end_kib))
        .put("idle_rss_peak_mib", mib_from_kib(idle.rss.peak_kib))
        .put("idle_snapshots", idle.snapshots)
        .put("idle_checks_seen", idle.checks_seen)
        .put("cold_start_s", secs(running.first_snapshot))
        .put("cold_start_cpu_s", num(startup_cpu, 2))
        .put("warm_restart_s", secs(warm))
        .put("warm_restart_cpu_s", num(warm_cpu, 2));
    line.finish();
}

/// Sit still for `window` and see what the watcher did.
fn watch_idle(vault: &Vault, window: Duration) -> Idle {
    let snapshots_before = snapshot_count(vault);
    let cpu_before = cpu_secs();
    // Sparse sampling: the harness must not add CPU of its own.
    let sampler = PeakRss::start(Duration::from_millis(250));
    let started = Instant::now();
    let mut checks_seen = 0;
    let mut last_check = last_check_ms(vault);
    while started.elapsed() < window {
        thread::sleep(Duration::from_millis(250));
        let check = last_check_ms(vault);
        if check != last_check {
            checks_seen += 1;
            last_check = check;
        }
    }
    let elapsed = started.elapsed();
    let cpu_used = cpu_secs().zip(cpu_before).map(|(end, start)| end - start);
    Idle {
        window: elapsed,
        cpu_pct: cpu_used.map(|used| used / elapsed.as_secs_f64() * 100.0),
        rss: sampler.finish(),
        snapshots: snapshot_count(vault) - snapshots_before,
        checks_seen,
    }
}
