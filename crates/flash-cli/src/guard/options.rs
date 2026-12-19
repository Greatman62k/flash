use std::ffi::{OsStr, OsString};

pub(super) struct ParsedArgs {
    long: Vec<(String, Option<OsString>)>,
    short: Vec<(char, Option<OsString>)>,
    positionals: Vec<OsString>,
    positionals_before_separator: Vec<OsString>,
}

impl ParsedArgs {
    pub(super) fn has_long(&self, full: &str) -> bool {
        self.long
            .iter()
            .any(|(name, _)| !name.is_empty() && full.starts_with(name))
    }

    pub(super) fn has_short(&self, flag: char) -> bool {
        self.short.iter().any(|(name, _)| *name == flag)
    }

    /// Whether a negated long option (for example `--no-dry-run`) was used.
    /// Prefix abbreviations are treated conservatively just like positive
    /// options in `has_long`.
    pub(super) fn has_negated_long(&self, full: &str) -> bool {
        self.long.iter().any(|(name, _)| {
            name.strip_prefix("no-")
                .is_some_and(|name| !name.is_empty() && full.starts_with(name))
        })
    }

    pub(super) fn long_values<'a>(
        &'a self,
        full: &'a str,
    ) -> impl Iterator<Item = Option<&'a OsStr>> + 'a {
        self.long
            .iter()
            .filter(move |(name, _)| !name.is_empty() && full.starts_with(name))
            .map(|(_, value)| value.as_deref())
    }

    /// Names of the long options as typed, which may be abbreviations.
    pub(super) fn long_names(&self) -> impl Iterator<Item = &str> + '_ {
        self.long.iter().map(|(name, _)| name.as_str())
    }

    pub(super) fn short_flags(&self) -> impl Iterator<Item = char> + '_ {
        self.short.iter().map(|(flag, _)| *flag)
    }

    pub(super) fn first_positional(&self) -> Option<&OsStr> {
        self.positional(0)
    }

    /// The first positional before `--`. This is useful for Git commands
    /// whose first positional is a subcommand, since values after `--` are
    /// pathspecs and must not be interpreted as subcommands.
    pub(super) fn first_positional_before_separator(&self) -> Option<&OsStr> {
        self.positionals_before_separator
            .first()
            .map(OsString::as_os_str)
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
        positionals_before_separator: Vec::new(),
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
            parsed.positionals_before_separator.push(arg.clone());
            index += 1;
            continue;
        };
        if text == "--" {
            options_done = true;
            index += 1;
            continue;
        }
        if text.starts_with("--") {
            index += parse_long(args, index, text, &mut parsed, value_long);
        } else if text.starts_with('-') && text.len() > 1 {
            index += parse_short(args, index, text, &mut parsed, value_short);
        } else {
            parsed.positionals.push(arg.clone());
            parsed.positionals_before_separator.push(arg.clone());
            index += 1;
        }
    }
    parsed
}

fn parse_long(
    args: &[OsString],
    index: usize,
    text: &str,
    parsed: &mut ParsedArgs,
    value_long: &[&str],
) -> usize {
    let long = &text[2..];
    let (name, attached) = match long.split_once('=') {
        Some((name, value)) => (name, Some(OsString::from(value))),
        None => (long, None),
    };
    if attached.is_some() {
        parsed.long.push((name.to_string(), attached));
        return 1;
    }
    if matches_long(name, value_long) {
        let value = args.get(index + 1).cloned();
        let consumed = if value.is_some() { 2 } else { 1 };
        parsed.long.push((name.to_string(), value));
        return consumed;
    }
    parsed.long.push((name.to_string(), None));
    1
}

fn parse_short(
    args: &[OsString],
    index: usize,
    text: &str,
    parsed: &mut ParsedArgs,
    value_short: &[char],
) -> usize {
    let chars: Vec<char> = text[1..].chars().collect();
    let mut consume_next = false;
    for (position, flag) in chars.iter().enumerate() {
        parsed.short.push((*flag, None));
        if value_short.contains(flag) {
            if position + 1 < chars.len() {
                let value: String = chars[position + 1..].iter().collect();
                if let Some((_, slot)) = parsed.short.last_mut() {
                    *slot = Some(OsString::from(value));
                }
            } else {
                consume_next = true;
            }
            break;
        }
    }
    if !consume_next {
        return 1;
    }
    let value = args.get(index + 1).cloned();
    let consumed = if value.is_some() { 2 } else { 1 };
    if let Some((_, slot)) = parsed.short.last_mut() {
        *slot = value;
    }
    consumed
}

fn matches_long(name: &str, options: &[&str]) -> bool {
    !name.is_empty() && options.iter().any(|full| full.starts_with(name))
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

pub(super) fn is_global_flag_option(arg: &OsStr) -> bool {
    matches!(
        arg.to_str(),
        Some(
            "--html-path"
                | "--man-path"
                | "--info-path"
                | "-p"
                | "--paginate"
                | "-P"
                | "--no-pager"
                | "--no-replace-objects"
                | "--bare"
                | "--no-optional-locks"
                | "--no-lazy-fetch"
                | "--no-advice"
                | "--literal-pathspecs"
                | "--glob-pathspecs"
                | "--noglob-pathspecs"
                | "--icase-pathspecs"
                | "--exec-path"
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
