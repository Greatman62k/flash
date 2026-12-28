//! Opt-in timing. Set `FLASH_PERF` to a file path; each flush appends one JSON
//! line holding every span and counter since the previous flush. When unset the
//! cost is one atomic load per probe.
//!
//! Spans are inclusive and nest. Spans taken on worker threads are summed
//! across threads, so their total can exceed the wall time.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

#[derive(Default)]
struct Data {
    /// count, total ns, max ns
    spans: BTreeMap<&'static str, (u64, u64, u64)>,
    counters: BTreeMap<&'static str, u64>,
}

static OUT: OnceLock<Option<PathBuf>> = OnceLock::new();
static DATA: Mutex<Option<Data>> = Mutex::new(None);

fn out() -> Option<&'static PathBuf> {
    OUT.get_or_init(|| std::env::var_os("FLASH_PERF").map(PathBuf::from))
        .as_ref()
}

fn with_data(f: impl FnOnce(&mut Data)) {
    if let Ok(mut data) = DATA.lock() {
        f(data.get_or_insert_with(Data::default));
    }
}

/// Records the time from creation to drop under `name`.
pub struct Span(Option<(&'static str, Instant)>);

pub fn span(name: &'static str) -> Span {
    Span(out().map(|_| (name, Instant::now())))
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some((name, start)) = self.0 {
            let ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
            with_data(|data| {
                let slot = data.spans.entry(name).or_default();
                slot.0 += 1;
                slot.1 += ns;
                slot.2 = slot.2.max(ns);
            });
        }
    }
}

pub fn time<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
    let _span = span(name);
    f()
}

pub fn add(name: &'static str, value: u64) {
    if out().is_some() {
        with_data(|data| *data.counters.entry(name).or_default() += value);
    }
}

/// Append what was collected, labelled `role`, and start again.
pub fn flush(role: &str) {
    let Some(path) = out() else { return };
    let Some(data) = DATA.lock().ok().and_then(|mut data| data.take()) else {
        return;
    };
    let role: String = role
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || " -_.".contains(*c))
        .take(80)
        .collect();
    let mut line = format!(
        "{{\"pid\":{},\"role\":\"{role}\",\"spans\":{{",
        std::process::id()
    );
    for (index, (name, (count, total, max))) in data.spans.iter().enumerate() {
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(line, "{comma}\"{name}\":[{count},{total},{max}]");
    }
    line.push_str("},\"counters\":{");
    for (index, (name, value)) in data.counters.iter().enumerate() {
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(line, "{comma}\"{name}\":{value}");
    }
    line.push_str("}}\n");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}
