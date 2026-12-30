//! Everywhere a shell line may reach, saved or copied before it runs: its own
//! folder, the folders the shell may be in, and those of the scripts it runs.

use std::path::{Path, PathBuf};

use super::warnings::Warning;
use super::{Blocked, home};
use crate::guard::hook::{
    HookGuard, Line, Live, Script, Terminal, at_risk_by_lines, elsewhere, of_terminals, refusal,
    scripts_run, written_lines,
};
use crate::trust;

/// Returns the projects that were not saved because protection is off.
pub(super) fn save_and_copy(
    guard: &mut HookGuard,
    command: &str,
    cwd: &Path,
    terminal: Option<Terminal>,
    warnings: &mut Vec<Warning>,
) -> Result<Vec<PathBuf>, Blocked> {
    let blocked = |error| Blocked {
        command: command.to_string(),
        error,
    };
    let mut off = guard.save_before(command, cwd).map_err(blocked)?;
    let mut scripts = scripts_run(command, cwd);
    let bodies: Vec<(&str, &Path)> = scripts
        .iter()
        .map(|script| (script.body.as_str(), script.cwd.as_path()))
        .collect();
    let mut other = elsewhere(command, cwd, &bodies);

    let mut dirs = vec![cwd.to_path_buf()];
    if let Some(terminal) = terminal {
        let mut ends: Vec<PathBuf> = sourced(&scripts).map(|script| script.end.clone()).collect();
        ends.extend(other.jumped.iter().cloned());
        let (followed, live) = follow(&terminal, command, cwd, &ends, warnings);
        of_terminals(&live, cwd, &mut other);
        off.extend(save_earlier(guard, command, &followed)?);
        dirs.extend(followed);
    }
    off.extend(save_earlier(guard, command, &other.jumped)?);
    dirs.extend(other.jumped.iter().cloned());
    // A script named from one of those folders is another file there.
    for dir in dirs.iter().skip(1) {
        for script in scripts_run(command, dir) {
            let seen = |old: &Script| old.body == script.body && old.cwd == script.cwd;
            if !scripts.iter().any(seen) {
                scripts.push(script);
            }
        }
    }
    off.extend(save_scripts(guard, command, &scripts)?);
    if scripts.iter().any(|script| script.lost) {
        warnings.push(said(
            "a script this line runs deletes or moves files in a folder Flash could not work out, so they may have no snapshot.",
        ));
    }
    // A script that runs in the shell moves the rest of the line with it.
    for script in sourced(&scripts) {
        let end = std::slice::from_ref(&script.end);
        off.extend(save_earlier(guard, command, end)?);
        dirs.push(script.end.clone());
    }
    off.extend(save_elsewhere(guard, command, &other.lines)?);
    warnings.extend(other.unseen.iter().map(|why| said(why)));
    // A script the line writes is not on disk yet, so its text is read here.
    let written = written_lines(command, cwd);
    off.extend(save_written(guard, command, &written, warnings));

    let lines: Vec<(&str, &Path)> = dirs
        .iter()
        .map(|dir| (command, dir.as_path()))
        .chain(
            scripts
                .iter()
                .map(|script| (script.body.as_str(), script.cwd.as_path())),
        )
        .chain(
            other
                .lines
                .iter()
                .map(|line| (line.text.as_str(), line.cwd.as_path())),
        )
        .chain(
            written
                .iter()
                .map(|(text, dir)| (text.as_str(), dir.as_path())),
        )
        .collect();
    let copied = home::keep(|flash| at_risk_by_lines(&lines, flash), command);
    warnings.extend(copied.map_err(blocked)?);
    Ok(off)
}

/// Save the projects a script the line writes may change. The text is a guess
/// at what will run, so a save that fails is said and refuses nothing.
fn save_written(
    guard: &mut HookGuard,
    command: &str,
    written: &[(String, PathBuf)],
    warnings: &mut Vec<Warning>,
) -> Vec<PathBuf> {
    let mut off = Vec::new();
    for (text, dir) in written {
        match guard.save_elsewhere(command, text, dir) {
            Ok(saved) => off.extend(saved),
            Err(error) => {
                let warning = said(&format!(
                    "a script this line writes may change a project that could not be saved first: {error:#}."
                ));
                if !warnings.iter().any(|seen| seen.text == warning.text) {
                    warnings.push(warning);
                }
            }
        }
    }
    off
}

/// Save what is run or changed somewhere else on the line's behalf.
fn save_elsewhere(
    guard: &mut HookGuard,
    command: &str,
    lines: &[Line],
) -> Result<Vec<PathBuf>, Blocked> {
    let blocked = |error| Blocked {
        command: command.to_string(),
        error,
    };
    let mut off = Vec::new();
    for line in lines {
        if line.typed
            && let Ok(trusted) = trust::trusted_home()
            && let Some(reason) = refusal(&line.text, &line.cwd, &trusted.path)
        {
            return Err(blocked(anyhow::anyhow!(reason)));
        }
        let saved = guard.save_elsewhere(command, &line.text, &line.cwd);
        off.extend(saved.map_err(blocked)?);
    }
    Ok(off)
}

/// The other folders the shell may be in: an earlier `cd` may have left it in
/// one of them.
fn follow(
    terminal: &Terminal,
    command: &str,
    cwd: &Path,
    ends: &[PathBuf],
    warnings: &mut Vec<Warning>,
) -> (Vec<PathBuf>, Live) {
    let followed = terminal.follow(command, cwd, ends);
    if followed.lost {
        warnings.push(said(
            "the terminal went to a folder Flash could not work out, so a relative path may reach files with no snapshot. Use full paths.",
        ));
    }
    if let Some(why) = followed.unread {
        warnings.push(said(&format!(
            "Flash could not read where your terminals are ({why}), so a `cd` you typed is not seen. Use full paths."
        )));
    }
    (followed.earlier, followed.live)
}

fn said(text: &str) -> Warning {
    Warning {
        text: text.to_string(),
        said: false,
    }
}

fn sourced(scripts: &[Script]) -> impl Iterator<Item = &Script> {
    scripts.iter().filter(|script| script.sourced)
}

/// Save what the scripts the line runs may change.
fn save_scripts(
    guard: &mut HookGuard,
    command: &str,
    scripts: &[Script],
) -> Result<Vec<PathBuf>, Blocked> {
    let mut off = Vec::new();
    for script in scripts {
        let saved = guard.save_before_script(command, &script.body, &script.cwd);
        off.extend(saved.map_err(|error| Blocked {
            command: command.to_string(),
            error,
        })?);
    }
    Ok(off)
}

/// Save what the line may change from each folder the shell may still be in.
fn save_earlier(
    guard: &mut HookGuard,
    command: &str,
    dirs: &[PathBuf],
) -> Result<Vec<PathBuf>, Blocked> {
    let blocked = |error| Blocked {
        command: command.to_string(),
        error,
    };
    let mut off = Vec::new();
    for dir in dirs {
        if let Ok(trusted) = trust::trusted_home()
            && let Some(reason) = refusal(command, dir, &trusted.path)
        {
            return Err(blocked(anyhow::anyhow!(reason)));
        }
        let saved = guard.save_elsewhere(command, command, dir);
        off.extend(saved.map_err(blocked)?);
    }
    Ok(off)
}
