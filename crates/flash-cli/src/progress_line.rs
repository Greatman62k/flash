//! Lines that show a long save is still moving.
//!
//! Nothing is said while a save is quick. After that, a whole line goes to
//! stderr now and then, so that Git's output and `--json` stay untouched.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use flash_engine::progress::Progress;

use crate::output;

const FIRST_AFTER: Duration = Duration::from_secs(2);
const THEN_EVERY: Duration = Duration::from_secs(5);

/// Run `save`, reporting on it for as long as it takes. `what` reads as the
/// start of a sentence, such as "saving a snapshot before git reset".
pub(crate) fn watch<T, E>(what: &str, save: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let progress = Progress::default();
    let shown = progress.clone();
    let started = Instant::now();
    let first = std::env::var("FLASH_PROGRESS_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or(FIRST_AFTER, Duration::from_millis);
    thread::scope(|scope| {
        let (finished, waiting) = mpsc::channel::<()>();
        let reporter = scope.spawn(move || report(what, &shown, &waiting, first, started));
        let result = {
            let _counting = progress.install();
            save()
        };
        drop(finished);
        let reported = reporter.join().unwrap_or(false);
        if reported && result.is_ok() {
            let seconds = started.elapsed().as_secs();
            let _ = output::error_line(format_args!("flash: snapshot saved ({seconds}s)"));
        }
        result
    })
}

/// Print until the save ends. Returns whether anything was printed.
fn report(
    what: &str,
    progress: &Progress,
    waiting: &Receiver<()>,
    first: Duration,
    started: Instant,
) -> bool {
    let mut wait = first;
    let mut reported = false;
    while waiting.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
        let (copied, total) = progress.files();
        let text = line(what, copied, total, started.elapsed().as_secs());
        let _ = output::error_line(format_args!("{text}"));
        reported = true;
        wait = THEN_EVERY;
    }
    reported
}

fn line(what: &str, copied: u64, total: u64, seconds: u64) -> String {
    if total == 0 {
        // Still looking for what changed, or waiting for another save.
        return format!("flash: {what}… ({seconds}s)");
    }
    let (copied, finishing) = (copied.min(total), copied >= total);
    if finishing {
        let total = grouped(total);
        return format!("flash: {what}: {total} files copied, finishing ({seconds}s)");
    }
    format!(
        "flash: {what}: {} of {} files copied ({seconds}s)",
        grouped(copied),
        grouped(total)
    )
}

/// `12000` as `12,000`.
pub(crate) fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{grouped, line};

    #[test]
    fn the_line_says_how_far_the_save_is() {
        let what = "saving";
        assert_eq!(line(what, 0, 0, 3), "flash: saving… (3s)");
        assert_eq!(
            line(what, 12_000, 42_000, 7),
            "flash: saving: 12,000 of 42,000 files copied (7s)"
        );
        assert_eq!(
            line(what, 5, 5, 9),
            "flash: saving: 5 files copied, finishing (9s)"
        );
    }

    #[test]
    fn numbers_are_grouped_in_threes() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
