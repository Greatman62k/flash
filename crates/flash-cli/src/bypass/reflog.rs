//! Parsing the repository's HEAD reflog for file-changing Git operations.
//!
//! The reflog is read as bytes: author names and messages are not assumed to be
//! UTF-8. Only the timestamp and the start of the message are used.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Op {
    Reset,
    Checkout,
    Rebase,
    Merge,
    Pull,
    CherryPick,
    Revert,
    Am,
}

impl Op {
    fn from_message(message: &[u8]) -> Option<Self> {
        let message = message.trim_ascii_start();
        if message.starts_with(b"reset:") {
            Some(Self::Reset)
        } else if message.starts_with(b"checkout:") {
            Some(Self::Checkout)
        } else if starts_word(message, b"rebase") {
            Some(Self::Rebase)
        } else if starts_word(message, b"merge") {
            Some(Self::Merge)
        } else if starts_word(message, b"pull") {
            Some(Self::Pull)
        } else if starts_word(message, b"cherry-pick") {
            Some(Self::CherryPick)
        } else if starts_word(message, b"revert") {
            Some(Self::Revert)
        } else if message.starts_with(b"am:") {
            Some(Self::Am)
        } else {
            None
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Reset => "reset",
            Self::Checkout => "checkout",
            Self::Rebase => "rebase",
            Self::Merge => "merge",
            Self::Pull => "pull",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
            Self::Am => "am",
        }
    }

    /// Whether a Guard snapshot whose command starts with `subcommand` can
    /// belong to this reflog operation.
    pub(super) fn accepts(self, subcommand: &str) -> bool {
        match self {
            Self::Reset => matches!(subcommand, "reset" | "stash"),
            Self::Checkout => matches!(subcommand, "checkout" | "switch"),
            Self::Rebase => matches!(subcommand, "rebase" | "pull"),
            Self::Merge => matches!(subcommand, "merge" | "pull"),
            Self::Pull => subcommand == "pull",
            Self::CherryPick => subcommand == "cherry-pick",
            Self::Revert => subcommand == "revert",
            Self::Am => subcommand == "am",
        }
    }
}

fn starts_word(message: &[u8], word: &[u8]) -> bool {
    message
        .strip_prefix(word)
        .is_some_and(|rest| rest.first().is_none_or(|byte| matches!(byte, b' ' | b':')))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Standalone,
    Start,
    Pick,
    Finish,
    Abort,
}

impl Step {
    fn from_message(message: &[u8]) -> Self {
        if contains(message, b"(start)") {
            Self::Start
        } else if contains(message, b"(pick)") {
            Self::Pick
        } else if contains(message, b"(finish)") {
            Self::Finish
        } else if contains(message, b"(abort)") {
            Self::Abort
        } else {
            Self::Standalone
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

pub(super) struct Entry {
    pub(super) time_ms: u64,
    pub(super) op: Op,
    step: Step,
}

/// A multi-step operation (`rebase`, `pull --rebase`) writes several reflog
/// entries, and `rebase --abort` writes a `reset:` right after it. Those belong
/// to the Guard snapshot that covered the first entry.
pub(super) fn continues(previous: Option<&Entry>, entry: &Entry) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    if previous.step == Step::Abort && entry.op == Op::Reset {
        return true;
    }
    previous.op == entry.op
        && matches!(previous.op, Op::Rebase | Op::Pull)
        && matches!(entry.step, Step::Pick | Step::Finish | Step::Abort)
}

/// File-changing entries in the reflog, oldest first.
pub(super) fn parse_destructive(reflog: &[u8]) -> Vec<Entry> {
    let mut entries = Vec::new();
    for line in reflog.split(|&byte| byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let Some(tab) = line.iter().position(|&byte| byte == b'\t') else {
            continue;
        };
        let message = &line[tab + 1..];
        let Some(op) = Op::from_message(message) else {
            continue;
        };
        let Some(time_ms) = reflog_time_ms(&line[..tab]) else {
            continue;
        };
        entries.push(Entry {
            time_ms,
            op,
            step: Step::from_message(message),
        });
    }
    entries
}

/// Read the Unix timestamp (seconds) from the reflog prefix, which ends with
/// `<timestamp> <timezone>` after the identity.
fn reflog_time_ms(prefix: &[u8]) -> Option<u64> {
    let mut end = prefix.len();
    while end > 0 && prefix[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    while end > 0 && !prefix[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    while end > 0 && prefix[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let digits_end = end;
    while end > 0 && prefix[end - 1].is_ascii_digit() {
        end -= 1;
    }
    if end == digits_end {
        return None;
    }
    let digits = std::str::from_utf8(&prefix[end..digits_end]).ok()?;
    digits.parse::<u64>().ok()?.checked_mul(1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZERO: &str = "0000000000000000000000000000000000000000";

    fn line(message: &str, time: u64) -> Vec<u8> {
        format!("{ZERO} {ZERO} Name <a@b.c> {time} +0300\t{message}\n").into_bytes()
    }

    #[test]
    fn parses_file_changing_operations_and_ignores_commits() {
        let mut reflog = Vec::new();
        reflog.extend(line("commit (initial): init", 1_700_000_000));
        reflog.extend(line("reset: moving to HEAD~1", 1_700_000_001));
        reflog.extend(line("checkout: moving from main to feat", 1_700_000_002));
        reflog.extend(line("rebase (start): checkout feat", 1_700_000_003));
        reflog.extend(line("merge feat: Fast-forward", 1_700_000_004));
        reflog.extend(line(
            "pull -q --rebase origin main (finish): returning",
            1_700_000_005,
        ));
        reflog.extend(line("cherry-pick: pick it", 1_700_000_006));
        reflog.extend(line("revert: Revert \"x\"", 1_700_000_007));
        reflog.extend(line("am: subject", 1_700_000_008));
        let entries = parse_destructive(&reflog);
        let ops: Vec<Op> = entries.iter().map(|entry| entry.op).collect();
        assert_eq!(
            ops,
            vec![
                Op::Reset,
                Op::Checkout,
                Op::Rebase,
                Op::Merge,
                Op::Pull,
                Op::CherryPick,
                Op::Revert,
                Op::Am
            ]
        );
        assert_eq!(entries[0].time_ms, 1_700_000_001_000);
    }

    #[test]
    fn a_non_utf8_author_name_does_not_break_parsing() {
        let mut reflog = Vec::new();
        reflog.extend_from_slice(b"0000000000000000000000000000000000000000 ");
        reflog.extend_from_slice(b"0000000000000000000000000000000000000000 ");
        reflog.extend_from_slice(b"Na\xffme <a@b.c> 1700000001 +0300\treset: moving to HEAD\n");
        let entries = parse_destructive(&reflog);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].op, Op::Reset);
        assert_eq!(entries[0].time_ms, 1_700_000_001_000);
    }

    #[test]
    fn malformed_lines_are_ignored() {
        assert!(parse_destructive(b"no tab here\n").is_empty());
        assert!(
            parse_destructive(b"0000 0000 Name <a@b.c> not-a-time +0300\treset: x\n").is_empty()
        );
        assert!(parse_destructive(b"\n\r\n").is_empty());
    }

    #[test]
    fn rebase_steps_and_abort_reset_continue_the_same_session() {
        let mut reflog = Vec::new();
        reflog.extend(line("rebase (start): checkout feat", 1_700_000_000));
        reflog.extend(line("rebase (pick): one", 1_700_000_001));
        reflog.extend(line(
            "rebase (abort): returning to refs/heads/main",
            1_700_000_002,
        ));
        reflog.extend(line("reset: moving to abcdef", 1_700_000_003));
        reflog.extend(line("reset: moving to 123456", 1_700_000_004));
        let entries = parse_destructive(&reflog);
        assert_eq!(entries.len(), 5);
        assert!(!continues(None, &entries[0]));
        assert!(continues(Some(&entries[0]), &entries[1]));
        assert!(continues(Some(&entries[1]), &entries[2]));
        assert!(continues(Some(&entries[2]), &entries[3]));
        assert!(!continues(Some(&entries[3]), &entries[4]));
    }

    #[test]
    fn a_standalone_pull_does_not_continue_into_another_pull() {
        let mut reflog = Vec::new();
        reflog.extend(line("pull: Fast-forward", 1_700_000_000));
        reflog.extend(line("pull: Fast-forward", 1_700_000_001));
        let entries = parse_destructive(&reflog);
        assert!(!continues(Some(&entries[0]), &entries[1]));
    }
}
