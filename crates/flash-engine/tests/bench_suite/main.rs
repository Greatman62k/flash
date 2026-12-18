#![forbid(unsafe_code)]

//! Workspace-scale benchmarks: cold scan, single edit, checkout burst, idle,
//! and one large file. Every test is `#[ignore]`d, so `make test` never runs
//! them. `make bench` runs each in its own process, which keeps one
//! benchmark's memory from showing up in the next one's numbers.
//!
//! ```text
//! cargo test --release -p flash-engine --test bench_suite -- --ignored --nocapture --test-threads=1
//! cargo test --release -p flash-engine --test bench_suite bench_cold_scan -- --ignored --nocapture
//! ```
//!
//! Each prints a `BENCH <name> key=value ...` line; set `BENCH_OUT=file` to
//! append those lines to a file. Sizes and locations are set by environment
//! variables, listed in `docs/BENCH.md`.

mod checkout_burst;
mod cold_scan;
mod edit_latency;
mod fixture;
mod idle;
mod large_file;
mod measure;
mod watching;

#[test]
#[ignore]
fn bench_cold_scan() {
    cold_scan::run();
}

#[test]
#[ignore]
fn bench_edit_latency() {
    edit_latency::run();
}

#[test]
#[ignore]
fn bench_checkout_burst() {
    checkout_burst::run();
}

#[test]
#[ignore]
fn bench_idle() {
    idle::run();
}

#[test]
#[ignore]
fn bench_large_file() {
    large_file::run();
}
