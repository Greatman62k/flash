//! The commands that may run while a project cannot be saved: each only clears
//! what stops the save. A FIFO or socket holds no data and may be removed. For
//! anything that holds data, see `stuck`.

use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;

use super::{parse, stuck};

/// Whether `line` is one command that only clears what stops the save.
pub(crate) fn only_clears_the_way(line: &str, cwd: &Path) -> bool {
    let Some(words) = parse::plain_command(line) else {
        return false;
    };
    let Some((program, args)) = words.split_first() else {
        return false;
    };
    let real = ["/bin/", "/usr/bin/"]
        .iter()
        .find_map(|dir| program.strip_prefix(dir))
        .unwrap_or(program);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    clears_the_way(real, &args, cwd)
}

/// The same for a command already split into its program and arguments.
pub(crate) fn clears_the_way(program: &str, args: &[&str], cwd: &Path) -> bool {
    match program {
        "rm" | "unlink" => all_special(args, cwd),
        "mv" => stuck::moves_aside(args, cwd),
        _ => false,
    }
}

/// Whether `args` to `rm` name at least one file, each a FIFO or a socket, and
/// ask for nothing beyond removing them.
fn all_special(args: &[&str], cwd: &Path) -> bool {
    let mut options = true;
    let mut named = false;
    for arg in args {
        if options && *arg == "--" {
            options = false;
        } else if options && arg.starts_with('-') {
            if !matches!(*arg, "-f" | "-v" | "-fv" | "-vf") {
                return false;
            }
        } else if is_special(cwd, arg) {
            named = true;
        } else {
            return false;
        }
    }
    named
}

/// Written out in full, so that `rm` is handed this very name.
fn is_special(cwd: &Path, name: &str) -> bool {
    !name.contains(['$', '`', '*', '?', '[', '{', '~'])
        && fs::symlink_metadata(cwd.join(name)).is_ok_and(|found| {
            let kind = found.file_type();
            kind.is_fifo() || kind.is_socket()
        })
}
