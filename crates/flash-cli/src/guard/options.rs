use std::ffi::{OsStr, OsString};

pub(super) struct ParsedArgs {
    long: Vec<String>,
    short: Vec<char>,
    positionals: Vec<OsString>,
}

impl ParsedArgs {
    pub(super) fn has_long(&self, full: &str) -> bool {
        self.long
            .iter()
            .any(|option| !option.is_empty() && full.starts_with(option))
    }

    pub(super) fn has_short(&self, flag: char) -> bool {
        self.short.contains(&flag)
    }

    pub(super) fn first_positional(&self) -> Option<&OsStr> {
        self.positional(0)
    }

    pub(super) fn positional(&self, index: usize) -> Option<&OsStr> {
        self.positionals.get(index).map(OsString::as_os_str)
    }

    pub(super) fn positional_count(&self) -> usize {
        self.positionals.len()
    }
}

pub(super) fn parse_args(
    args: &[OsString],
    value_long: &[&str],
    value_short: &[char],
) -> ParsedArgs {
    let mut parsed = ParsedArgs {
        long: Vec::new(),
        short: Vec::new(),
        positionals: Vec::new(),
    };
    let mut options_done = false;
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        if options_done {
            parsed.positionals.push(arg.clone());
            index += 1;
            continue;
        }
        let Some(text) = arg.to_str() else {
            parsed.positionals.push(arg.clone());
            index += 1;
            continue;
        };
        if text == "--" {
            options_done = true;
            index += 1;
            continue;
        }
        index += parse_option(arg, text, &mut parsed, value_long, value_short);
    }
    parsed
}

fn is_value_long(name: &str, value_long: &[&str]) -> bool {
    !name.is_empty() && value_long.iter().any(|full| full.starts_with(name))
}

fn parse_option(
    arg: &OsString,
    text: &str,
    parsed: &mut ParsedArgs,
    value_long: &[&str],
    value_short: &[char],
) -> usize {
    if let Some(long) = text.strip_prefix("--") {
        let (name, has_value) = match long.split_once('=') {
            Some((name, _)) => (name, true),
            None => (long, false),
        };
        parsed.long.push(name.to_string());
        return if !has_value && is_value_long(name, value_long) {
            2
        } else {
            1
        };
    }
    if text.starts_with('-') && text.len() > 1 {
        let chars: Vec<char> = text[1..].chars().collect();
        let mut consume_next = false;
        for (position, flag) in chars.iter().enumerate() {
            parsed.short.push(*flag);
            if value_short.contains(flag) {
                consume_next = position + 1 == chars.len();
                break;
            }
        }
        return if consume_next { 2 } else { 1 };
    }
    parsed.positionals.push(arg.clone());
    1
}

pub(super) fn is_global_value_option(arg: &OsStr) -> bool {
    matches!(
        arg.to_str(),
        Some(
            "-C" | "-c"
                | "--git-dir"
                | "--work-tree"
                | "--namespace"
                | "--config-env"
                | "--super-prefix"
                | "--attr-source"
        )
    )
}

pub(super) fn is_global_attached_option(arg: &OsStr) -> bool {
    let bytes = arg.as_encoded_bytes();
    (bytes.starts_with(b"-C") || bytes.starts_with(b"-c")) && bytes.len() > 2
        || bytes.starts_with(b"--git-dir=")
        || bytes.starts_with(b"--work-tree=")
        || bytes.starts_with(b"--namespace=")
        || bytes.starts_with(b"--config-env=")
        || bytes.starts_with(b"--super-prefix=")
        || bytes.starts_with(b"--attr-source=")
        || bytes.starts_with(b"--exec-path=")
}
