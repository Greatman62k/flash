//! The recipes `make` runs, read as the shell lines they are.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::makefile::{LONGEST, Makefile};
use super::parse;
use super::scripts::go_to;

/// The most targets followed for one `make`, and the longest name of one:
/// a pattern rule can name a longer one each time.
const TARGETS: usize = 1024;
const NAME: usize = 512;

#[derive(Default)]
struct Asked {
    dir: PathBuf,
    files: Vec<String>,
    goals: Vec<String>,
    given: HashMap<String, String>,
}

/// A rule that runs, the target it runs for and the part `%` stands for.
struct Run {
    rule: usize,
    target: String,
    stem: String,
}

/// The recipe lines `make` runs when given `args` in `cwd`, and its folder.
pub(super) fn recipes(args: &[String], cwd: &Path) -> Option<(String, PathBuf)> {
    let asked = asked(args, cwd);
    let mut files = asked.files;
    if files.is_empty() {
        let usual = ["GNUmakefile", "makefile", "Makefile"];
        let found = usual.iter().find(|name| asked.dir.join(name).is_file())?;
        files.push((*found).to_string());
    }
    let mut makefile = Makefile::new(asked.dir, asked.given);
    for file in &files {
        makefile.load(file);
    }
    let runs = makefile.runs(&asked.goals);
    let body = makefile.body(&runs);
    (!body.is_empty()).then_some((body, makefile.dir))
}

fn asked(args: &[String], cwd: &Path) -> Asked {
    let mut asked = Asked {
        dir: cwd.to_path_buf(),
        ..Asked::default()
    };
    let mut rest = args.iter().map(String::as_str);
    while let Some(word) = rest.next() {
        if let Some(long) = word.strip_prefix("--") {
            let (name, joined) = long
                .split_once('=')
                .map_or((long, None), |(name, value)| (name, Some(value)));
            let option = match name {
                "directory" => 'C',
                "file" | "makefile" => 'f',
                _ => continue,
            };
            asked.option(option, joined.or_else(|| rest.next()));
        } else if let Some(short) = word.strip_prefix('-') {
            // `-sC dir`: the first option that takes a value ends the word.
            let takes = |ch: char| matches!(ch, 'C' | 'f' | 'I' | 'o' | 'W');
            if let Some((at, option)) = short.char_indices().find(|(_, ch)| takes(*ch)) {
                let joined = Some(&short[at + 1..]).filter(|value| !value.is_empty());
                asked.option(option, joined.or_else(|| rest.next()));
            }
        } else if let Some((name, value)) = word.split_once('=') {
            asked.given.insert(name.to_string(), value.to_string());
        } else if word.parse::<f64>().is_err() {
            // A number is what `-j` or `-l` was given.
            asked.goals.push(word.to_string());
        }
    }
    asked
}

impl Asked {
    fn option(&mut self, option: char, value: Option<&str>) {
        let Some(value) = value else { return };
        match option {
            'C' => {
                if let Some(dir) = parse::expand(&self.dir, value) {
                    self.dir = dir;
                }
            }
            'f' => self.files.push(value.to_string()),
            _ => {}
        }
    }
}

impl Makefile {
    /// The rules that run for `goals`, what they need first.
    fn runs(&mut self, goals: &[String]) -> Vec<Run> {
        let mut queue: Vec<String> = goals.to_vec();
        if queue.is_empty() {
            queue.extend(self.default_goal());
        }
        let mut seen = HashSet::new();
        let mut all = false;
        let mut runs = Vec::new();
        while let Some(name) = queue.pop() {
            if seen.len() >= TARGETS || name.len() > NAME || !seen.insert(name.clone()) {
                continue;
            }
            // A name that could not be filled in may be any of them.
            if name.contains('$') && !all {
                all = true;
                queue.extend(self.rules.iter().flat_map(|rule| rule.targets.clone()));
            }
            let mut made = false;
            for (at, rule) in self.rules.iter().enumerate() {
                if rule.targets.contains(&name) {
                    made |= !rule.recipe.is_empty();
                    queue.extend(rule.needs.iter().cloned());
                    runs.push(Run {
                        rule: at,
                        target: name.clone(),
                        stem: String::new(),
                    });
                }
            }
            if !made {
                self.patterns(&name, &mut queue, &mut runs);
            }
        }
        runs.reverse();
        runs
    }

    fn patterns(&self, name: &str, queue: &mut Vec<String>, runs: &mut Vec<Run>) {
        for (at, rule) in self.rules.iter().enumerate() {
            let stem = rule.targets.iter().find_map(|target| {
                let (before, after) = target.split_once('%')?;
                name.strip_prefix(before)?.strip_suffix(after)
            });
            if let Some(stem) = stem {
                queue.extend(rule.needs.iter().map(|need| need.replace('%', stem)));
                runs.push(Run {
                    rule: at,
                    target: name.to_string(),
                    stem: stem.to_string(),
                });
            }
        }
    }

    fn default_goal(&mut self) -> Option<String> {
        if let Some(goal) = self.values.get(".DEFAULT_GOAL") {
            return Some(goal.clone());
        }
        let mut targets = self.rules.iter().filter_map(|rule| rule.targets.first());
        targets
            .find(|target| !target.starts_with('.') && !target.contains('%'))
            .cloned()
    }

    /// Each recipe line has a shell of its own, which starts in this folder.
    fn body(&mut self, runs: &[Run]) -> String {
        let one_shell = self
            .rules
            .iter()
            .any(|rule| rule.targets.iter().any(|target| target == ".ONESHELL"));
        let start = go_to(&self.dir);
        let mut body = String::new();
        for run in runs {
            let recipe = self.rules[run.rule].recipe.clone();
            let automatic = [("@", run.target.as_str()), ("*", run.stem.as_str())];
            for (at, command) in recipe.iter().enumerate() {
                if at == 0 || !one_shell {
                    body.push_str(&start);
                }
                body.push_str(&self.fill(command, &automatic, 0));
                body.push('\n');
                if body.len() > LONGEST {
                    return body;
                }
            }
        }
        body
    }
}
