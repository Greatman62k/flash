//! Where else a line runs, besides the folder the hook was told: where a jump
//! tool or a function takes it, in another shell it hands commands to, and
//! where the programs it starts go.

use std::path::{Path, PathBuf};

use super::remote::{self, Inner, quote};
use super::{jumps, live_shells, parse, programs};
use crate::project;

/// The most lines looked at for one line.
const MOST: usize = 64;

/// A shell line, or one that stands for what is changed, and where it runs.
pub(crate) struct Line {
    pub(crate) text: String,
    pub(crate) cwd: PathBuf,
    /// The agent wrote it, so it may not switch Flash off.
    pub(crate) typed: bool,
}

#[derive(Default)]
pub(crate) struct Elsewhere {
    pub(crate) lines: Vec<Line>,
    /// Folders the line's own commands may run in.
    pub(crate) jumped: Vec<PathBuf>,
    /// Why something gets no snapshot.
    pub(crate) unseen: Vec<String>,
}

impl Elsewhere {
    fn add(&mut self, text: &str, cwd: &Path, typed: bool) {
        let seen = self
            .lines
            .iter()
            .any(|line| line.text == text && line.cwd == cwd);
        if !seen && self.lines.len() < MOST {
            self.lines.push(Line {
                text: text.to_string(),
                cwd: cwd.to_path_buf(),
                typed,
            });
        }
    }

    fn say(&mut self, why: String) {
        if !self.unseen.contains(&why) {
            self.unseen.push(why);
        }
    }
}

/// What `command` and the scripts `bodies` it runs reach from `cwd`.
pub(crate) fn elsewhere(command: &str, cwd: &Path, bodies: &[(&str, &Path)]) -> Elsewhere {
    let mut out = Elsewhere::default();
    let Ok(home) = project::home_dir() else {
        return out;
    };
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    if !parse::may_change(command) {
        return out;
    }

    let jumped = jumps::jumped(command, &cwd, &home);
    if jumped.lost {
        out.say(
            "this line jumps somewhere Flash could not fully work out, so files there may have no snapshot. Use full paths."
                .into(),
        );
    }
    for body in &jumped.bodies {
        out.add(body, &cwd, false);
    }
    out.jumped = jumped.dirs;

    let lines: Vec<(&str, &Path)> = std::iter::once((command, cwd.as_path()))
        .chain(bodies.iter().copied())
        .collect();
    for (line, dir) in lines {
        for inner in remote::inner(line, dir, &home) {
            take(inner, dir, &home, &mut out);
        }
        add_programs(line, dir, &home, &mut out);
        if parse::scan(line, dir).lost_removal {
            out.say(
                "this line runs `cd` to a folder Flash could not work out, then removes or overwrites something, so those files may have no snapshot. Use full paths."
                    .into(),
            );
        }
    }
    // What another shell is handed may start a program too.
    let handed: Vec<(String, PathBuf)> = out
        .lines
        .iter()
        .filter(|line| line.typed)
        .map(|line| (line.text.clone(), line.cwd.clone()))
        .collect();
    for (line, dir) in handed {
        add_programs(&line, &dir, &home, &mut out);
    }
    out
}

fn add_programs(line: &str, cwd: &Path, home: &Path, out: &mut Elsewhere) {
    let found = programs::programs(line, cwd, home);
    if found.lost {
        out.say(
            "a program this line runs changes files after going to a folder Flash could not work out, so they may have no snapshot."
                .into(),
        );
    }
    for (text, dir) in found.lines {
        out.add(&text, &dir, false);
    }
}

/// What the SSH and container sessions of the terminals add for a line run
/// from `cwd`.
pub(crate) fn of_terminals(live: &live_shells::Live, cwd: &Path, out: &mut Elsewhere) {
    for host in &live.remote {
        out.say(format!(
            "a terminal is connected to {host} over SSH. Flash saves nothing there."
        ));
    }
    let Ok(home) = project::home_dir() else {
        return;
    };
    for args in &live.containers {
        for inner in remote::attached(args, cwd) {
            take(inner, cwd, &home, out);
        }
    }
}

fn take(inner: Inner, cwd: &Path, home: &Path, out: &mut Elsewhere) {
    match inner {
        Inner::Line { text, cwd } => {
            // A shell left there may be given more later.
            out.add(
                if text.is_empty() {
                    "flash-shell"
                } else {
                    &text
                },
                &cwd,
                true,
            );
        }
        Inner::Keys { text } => {
            let panes = live_shells::multiplexed(home).unwrap_or_else(|why| {
                out.say(format!(
                    "Flash could not read where the panes are ({why}), so what is typed there may have no snapshot."
                ));
                Vec::new()
            });
            for pane in std::iter::once(cwd.to_path_buf()).chain(panes) {
                out.add(&text, &pane, true);
            }
        }
        Inner::Mounted { folders } => {
            // Named as something that may be changed, whole.
            let names: Vec<String> = folders
                .iter()
                .filter_map(|folder| folder.to_str().map(quote))
                .collect();
            out.add(&format!("flash-mounted {}", names.join(" ")), cwd, false);
        }
        Inner::Unseen(why) => out.say(why),
    }
}
