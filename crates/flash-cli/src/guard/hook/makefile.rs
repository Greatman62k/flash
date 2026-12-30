//! A makefile read into its rules and variables.
//!
//! This is not `make`: conditionals are not evaluated, so both sides count, and
//! functions are left as they are. Reading too much only saves more.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::parse;
use super::scripts::small_text;

/// The most makefiles read for one `make`.
const FILES: usize = 16;
/// The most variables filled in for one `make`, so that values that name each
/// other cannot hold up the hook.
const FILLS: usize = 20_000;
/// The longest text filling in may produce.
pub(super) const LONGEST: usize = 64 * 1024;

pub(super) struct Rule {
    pub(super) targets: Vec<String>,
    pub(super) needs: Vec<String>,
    pub(super) recipe: Vec<String>,
}

pub(super) struct Makefile {
    pub(super) dir: PathBuf,
    pub(super) values: HashMap<String, String>,
    /// Set on the command line, which the file cannot change.
    given: HashSet<String>,
    pub(super) rules: Vec<Rule>,
    files: usize,
    fills: usize,
}

impl Makefile {
    pub(super) fn new(dir: PathBuf, given: HashMap<String, String>) -> Self {
        let mut values = HashMap::from([
            ("MAKE".to_string(), "make".to_string()),
            ("CURDIR".to_string(), dir.to_string_lossy().into_owned()),
            ("RM".to_string(), "rm -f".to_string()),
        ]);
        let names = given.keys().cloned().collect();
        values.extend(given);
        Self {
            dir,
            values,
            given: names,
            rules: Vec::new(),
            files: 0,
            fills: FILLS,
        }
    }

    pub(super) fn load(&mut self, file: &str) {
        if self.files >= FILES {
            return;
        }
        self.files += 1;
        let path = parse::expand(&self.dir, file);
        let Some(text) = path.and_then(|path| small_text(&path)) else {
            return;
        };
        // The rule that recipe lines belong to.
        let mut open = None;
        let mut defining = false;
        for line in joined(&text) {
            let trimmed = line.trim();
            if defining {
                defining = trimmed != "endef";
            } else if let Some(command) = line.strip_prefix('\t')
                && let Some(rule) = open
            {
                self.add(rule, command);
            } else if !trimmed.is_empty() && !trimmed.starts_with('#') && !conditional(trimmed) {
                defining = trimmed.starts_with("define ");
                open = self.read(&trimmed.replace("\\\n", " "));
            }
        }
    }

    /// Take in a line that is not a recipe's. Returns the rule it opens.
    fn read(&mut self, line: &str) -> Option<usize> {
        let mut words = line.split_whitespace();
        if matches!(words.next(), Some("include" | "-include" | "sinclude")) {
            let named = self.fill(line, &[], 0);
            for file in named.split_whitespace().skip(1) {
                self.load(file);
            }
            return None;
        }
        if self.assign(line) {
            return None;
        }
        let (targets, rest) = line.split_once(':')?;
        let rest = rest.trim_start_matches(':');
        let (needs, command) = rest
            .split_once(';')
            .map_or((rest, None), |(needs, command)| (needs, Some(command)));
        let needs = if sets_a_value(needs) { "" } else { needs };
        let targets = self.words(targets);
        let needs = self.words(needs);
        self.rules.push(Rule {
            targets,
            needs,
            recipe: Vec::new(),
        });
        let rule = self.rules.len() - 1;
        if let Some(command) = command {
            self.add(rule, command);
        }
        Some(rule)
    }

    fn words(&mut self, text: &str) -> Vec<String> {
        let text = self.fill(text, &[], 0);
        let words = text.split_whitespace().filter(|word| *word != "|");
        words.map(ToOwned::to_owned).collect()
    }

    fn add(&mut self, rule: usize, command: &str) {
        let command = command.trim_start_matches(['@', '-', '+', ' ', '\t']);
        if let Some(rule) = self.rules.get_mut(rule) {
            rule.recipe.push(command.to_string());
        }
    }

    /// Whether `line` sets a variable, which is then remembered.
    fn assign(&mut self, line: &str) -> bool {
        let Some((left, value)) = line.split_once('=') else {
            return false;
        };
        let name = left.trim_end_matches([':', '?', '+', '!']);
        let operator = &left[name.len()..];
        let mut name = name.trim();
        for word in ["export ", "override ", "private "] {
            name = name.strip_prefix(word).unwrap_or(name).trim_start();
        }
        if name.is_empty() || name.contains([':', ' ', '\t']) {
            return false;
        }
        if !self.given.contains(name) {
            let value = value.trim();
            let old = self.values.get(name);
            let value = match (operator, old) {
                ("?", Some(old)) => old.clone(),
                ("+", Some(old)) => format!("{old} {value}"),
                // Filled in at once, so that it may name itself.
                (":" | "::", _) => self.fill(value, &[], 0),
                _ => value.to_string(),
            };
            self.values.insert(name.to_string(), value);
        }
        true
    }

    /// Fill in the variables of `text`. One that is not known is left for the
    /// shell's reader, which knows the environment.
    pub(super) fn fill(&mut self, text: &str, automatic: &[(&str, &str)], depth: usize) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            let Some(first) = rest.chars().next() else {
                out.push('$');
                break;
            };
            if first == '$' {
                out.push('$');
                rest = &rest[1..];
                continue;
            }
            let (name, length, bracketed) = match enclosed(rest) {
                Some(inner) => (inner, inner.len() + 2, true),
                None => (&rest[..first.len_utf8()], first.len_utf8(), false),
            };
            rest = &rest[length..];
            out.push_str(&self.value(name, bracketed, automatic, depth));
            if out.len() > LONGEST {
                return out;
            }
        }
        out.push_str(rest);
        out
    }

    fn value(
        &mut self,
        name: &str,
        bracketed: bool,
        automatic: &[(&str, &str)],
        depth: usize,
    ) -> String {
        if let Some((_, value)) = automatic.iter().find(|(known, _)| *known == name) {
            return (*value).to_string();
        }
        let can_fill = depth < 8 && self.fills > 0;
        if can_fill && let Some(value) = self.values.get(name).cloned() {
            self.fills -= 1;
            return self.fill(&value, automatic, depth + 1);
        }
        if !bracketed {
            return format!("${name}");
        }
        // A function call keeps its brackets.
        if name.contains([' ', '\t', ',', ':', '$', '(']) {
            return format!("$({name})");
        }
        format!("${{{name}}}")
    }
}

/// The lines of a makefile, with each one that goes on put back together.
fn joined(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut held = String::new();
    for line in text.lines() {
        if held.is_empty() {
            held.push_str(line);
        } else {
            held.push('\n');
            held.push_str(line.strip_prefix('\t').unwrap_or(line));
        }
        let slashes = held.chars().rev().take_while(|ch| *ch == '\\').count();
        if slashes % 2 == 0 {
            lines.push(std::mem::take(&mut held));
        }
    }
    if !held.is_empty() {
        lines.push(held);
    }
    lines
}

/// Whether this is the `NAME = value` of `target: NAME = value`, and not the
/// `$(SOURCES:.c=.o)` a target needs.
fn sets_a_value(needs: &str) -> bool {
    needs
        .split_once('=')
        .is_some_and(|(name, _)| !name.contains('$'))
}

fn conditional(line: &str) -> bool {
    let first = line.split([' ', '\t', '(']).next();
    matches!(
        first,
        Some("ifeq" | "ifneq" | "ifdef" | "ifndef" | "else" | "endif")
    )
}

/// What is inside the bracket `text` starts with.
fn enclosed(text: &str) -> Option<&str> {
    let (open, close) = match text.chars().next()? {
        '(' => ('(', ')'),
        '{' => ('{', '}'),
        _ => return None,
    };
    let mut depth = 0;
    for (at, ch) in text.char_indices() {
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some(&text[1..at]);
            }
        }
    }
    None
}
