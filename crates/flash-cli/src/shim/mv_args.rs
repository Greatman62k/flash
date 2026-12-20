//! Read the options of `mv` far enough to know which operands it writes to.
//!
//! GNU `mv` accepts long options in full, as any unambiguous prefix, attached
//! to a value with `=`, and anywhere among the operands. Short options may be
//! clustered. Short clusters and long options are parsed by separate
//! functions, so a `--long` argument can never be read as a cluster of short
//! options. An option that cannot be identified is recorded instead of
//! guessed at: `mv` may take a value we did not skip, or write somewhere we
//! did not see.

use std::ffi::OsString;

use super::option_order::OptionOrder;

/// What the operands of one `mv` command line say about where it writes.
#[derive(Default)]
pub(super) struct MvArgs {
    pub(super) sources: Vec<OsString>,
    pub(super) target_directory: Option<OsString>,
    pub(super) no_target_directory: bool,
    /// An option was unknown, ambiguous or malformed. Callers must treat the
    /// command as able to write anywhere.
    pub(super) unrecognized_option: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Never,
    Required,
    /// The optional value is only accepted when attached with `=`.
    AttachedOnly,
}

#[derive(Clone, Copy)]
enum Effect {
    TargetDirectory,
    NoTargetDirectory,
    Ignored,
}

struct LongOption {
    name: &'static str,
    value: Value,
    effect: Effect,
}

const fn long(name: &'static str, value: Value, effect: Effect) -> LongOption {
    LongOption {
        name,
        value,
        effect,
    }
}

/// The long options of GNU coreutils `mv`.
const LONG_OPTIONS: &[LongOption] = &[
    long("backup", Value::AttachedOnly, Effect::Ignored),
    long("context", Value::Never, Effect::Ignored),
    long("debug", Value::Never, Effect::Ignored),
    long("exchange", Value::Never, Effect::Ignored),
    long("force", Value::Never, Effect::Ignored),
    long("help", Value::Never, Effect::Ignored),
    long("interactive", Value::Never, Effect::Ignored),
    long("no-clobber", Value::Never, Effect::Ignored),
    long("no-copy", Value::Never, Effect::Ignored),
    long(
        "no-target-directory",
        Value::Never,
        Effect::NoTargetDirectory,
    ),
    long("strip-trailing-slashes", Value::Never, Effect::Ignored),
    long("suffix", Value::Required, Effect::Ignored),
    long("target-directory", Value::Required, Effect::TargetDirectory),
    long("update", Value::AttachedOnly, Effect::Ignored),
    long("verbose", Value::Never, Effect::Ignored),
    long("version", Value::Never, Effect::Ignored),
];

/// Short options that take no value, from GNU `mv` and BSD `mv`. `T`, `t` and
/// `S` are handled separately because they change the destination or take a
/// value.
const SHORT_FLAGS: &str = "bfhinuvxZ";

enum LongMatch {
    Option(&'static LongOption),
    Ambiguous,
    Unknown,
}

/// Resolve a long option name the way `getopt_long` does: an exact name wins,
/// otherwise a prefix that matches exactly one option.
fn match_long(name: &str) -> LongMatch {
    if name.is_empty() {
        return LongMatch::Unknown;
    }
    if let Some(exact) = LONG_OPTIONS.iter().find(|option| option.name == name) {
        return LongMatch::Option(exact);
    }
    let mut candidates = LONG_OPTIONS
        .iter()
        .filter(|option| option.name.starts_with(name));
    match (candidates.next(), candidates.next()) {
        (Some(only), None) => LongMatch::Option(only),
        (Some(_), Some(_)) => LongMatch::Ambiguous,
        (None, _) => LongMatch::Unknown,
    }
}

pub(super) fn parse(args: &[OsString], order: OptionOrder) -> MvArgs {
    let mut parsed = MvArgs::default();
    let mut options_done = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        if options_done {
            parsed.sources.push(arg.clone());
            continue;
        }
        let Some(text) = arg.to_str() else {
            if arg.as_encoded_bytes().starts_with(b"-") {
                parsed.unrecognized_option = true;
            } else {
                parsed.sources.push(arg.clone());
                options_done |= order.ends_at_first_operand();
            }
            continue;
        };
        let next = args.get(index);
        let consumed_next = if text == "--" {
            options_done = true;
            false
        } else if let Some(body) = text.strip_prefix("--") {
            parse_long(body, next, &mut parsed)
        } else if let Some(cluster) = text.strip_prefix('-').filter(|rest| !rest.is_empty()) {
            parse_short_cluster(cluster, next, &mut parsed)
        } else {
            parsed.sources.push(arg.clone());
            options_done |= order.ends_at_first_operand();
            false
        };
        if consumed_next {
            index += 1;
        }
    }
    parsed
}

/// Parse one `--name[=value]` argument. Returns whether the next argument was
/// consumed as this option's value.
fn parse_long(body: &str, next: Option<&OsString>, parsed: &mut MvArgs) -> bool {
    let (name, attached) = match body.split_once('=') {
        Some((name, value)) => (name, Some(OsString::from(value))),
        None => (body, None),
    };
    let LongMatch::Option(option) = match_long(name) else {
        // Unknown or ambiguous: GNU `mv` refuses to run, but a newer or
        // different `mv` might accept it with a value we cannot place.
        parsed.unrecognized_option = true;
        return false;
    };
    let (value, consumed_next) = match (option.value, attached) {
        (Value::Never, Some(_)) => {
            parsed.unrecognized_option = true;
            return false;
        }
        (Value::Never | Value::AttachedOnly, None) => (None, false),
        (Value::AttachedOnly, Some(value)) => (Some(value), false),
        (Value::Required, Some(value)) => (Some(value), false),
        (Value::Required, None) => (next.cloned(), next.is_some()),
    };
    match option.effect {
        Effect::TargetDirectory => parsed.target_directory = value,
        Effect::NoTargetDirectory => parsed.no_target_directory = true,
        Effect::Ignored => {}
    }
    consumed_next
}

/// Parse one `-abc` cluster. Returns whether the next argument was consumed as
/// the value of a trailing `-t` or `-S`.
fn parse_short_cluster(cluster: &str, next: Option<&OsString>, parsed: &mut MvArgs) -> bool {
    for (position, flag) in cluster.char_indices() {
        let rest = &cluster[position + flag.len_utf8()..];
        match flag {
            't' | 'S' => {
                let (value, consumed_next) = if rest.is_empty() {
                    (next.cloned(), next.is_some())
                } else {
                    (Some(OsString::from(rest)), false)
                };
                if flag == 't' {
                    parsed.target_directory = value;
                }
                return consumed_next;
            }
            'T' => parsed.no_target_directory = true,
            known if SHORT_FLAGS.contains(known) => {}
            _ => parsed.unrecognized_option = true,
        }
    }
    false
}

#[cfg(test)]
#[path = "mv_args_tests.rs"]
mod tests;
