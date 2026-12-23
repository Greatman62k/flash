//! Probe how fresh shells resolve `git` and check the current `BASH_ENV`.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::setup::fish;
use crate::setup::{
    DoctorCheckState, DoctorReport, SetupPaths, home_dir, is_executable_file, path_from_bytes,
    trim_newline,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

struct ProbeSpec {
    name: &'static str,
    program: &'static str,
    args: &'static [&'static str],
    /// Extra variables for this probe, on top of the clean probe environment.
    env: &'static [(&'static str, &'static str)],
}

/// What sshd gives a remote command. Bash treats `bash -c` with these set as
/// run by a remote shell daemon: it reads `~/.bashrc` and ignores `BASH_ENV`,
/// so this mode is not covered by the plain `bash -c` probe.
const SSHD_ENV: &[(&str, &str)] = &[
    ("SSH_CLIENT", "127.0.0.1 40000 22"),
    ("SSH_CONNECTION", "127.0.0.1 40000 127.0.0.1 22"),
];

const PROBES: &[ProbeSpec] = &[
    ProbeSpec {
        name: "Non-interactive bash (bash -c)",
        program: "bash",
        args: &["-c", "command -v git"],
        env: &[],
    },
    ProbeSpec {
        name: "Login bash (bash -lc)",
        program: "bash",
        args: &["-lc", "command -v git"],
        env: &[],
    },
    ProbeSpec {
        name: "Interactive bash (bash -ic)",
        program: "bash",
        args: &["-ic", "command -v git"],
        env: &[],
    },
    ProbeSpec {
        name: "POSIX sh (sh -c)",
        program: "sh",
        args: &["-c", "command -v git"],
        env: &[],
    },
    ProbeSpec {
        name: "sshd-style bash (bash -c over ssh)",
        program: "bash",
        args: &["-c", "command -v git"],
        env: SSHD_ENV,
    },
    ProbeSpec {
        name: "zsh (zsh -c)",
        program: "zsh",
        args: &["-c", "command -v git"],
        env: &[],
    },
    ProbeSpec {
        name: "Login zsh (zsh -lc)",
        program: "zsh",
        args: &["-lc", "command -v git"],
        env: &[],
    },
    ProbeSpec {
        name: "fish (fish -c)",
        program: "fish",
        args: &["-c", "command -v git"],
        env: &[],
    },
    ProbeSpec {
        name: "Interactive fish (fish -ic)",
        program: "fish",
        args: &["-ic", "command -v git"],
        env: &[],
    },
    ProbeSpec {
        name: "Login fish (fish -lc)",
        program: "fish",
        args: &["-lc", "command -v git"],
        env: &[],
    },
];

/// Add shell probe checks to the doctor report.
pub(crate) fn check_shells(
    paths: &SetupPaths,
    current_path: Option<&OsStr>,
    report: &mut DoctorReport,
    preserve_current_path: bool,
) {
    let home = match home_dir() {
        Ok(home) => home,
        Err(error) => {
            report.add_state(
                "Shell probes",
                DoctorCheckState::Fail,
                vec![format!("cannot determine home directory: {error}")],
            );
            return;
        }
    };
    let probe_path = if preserve_current_path {
        probe_path_with_wrapper(paths, current_path)
    } else {
        probe_path(paths, current_path)
    };
    let bash_env = std::env::var_os("BASH_ENV");
    let wrapper = paths.flash_home.join("bin/git");
    let fish_hooked = paths
        .shell_files
        .iter()
        .any(|file| fish::is_fish_file(file));
    if !fish_hooked && !paths.shell_files.is_empty() && find_program(&probe_path, "fish").is_some()
    {
        report.add_state(
            "fish hook",
            DoctorCheckState::Warn,
            vec![format!(
                "fish is installed but has no Flash hook, so it may run Git unguarded; create {} and run `flash setup`",
                fish::config_dir(&home).display()
            )],
        );
    }
    for spec in PROBES {
        // Fish without a configuration folder has no hook to test.
        if spec.program == "fish" && !fish_hooked {
            continue;
        }
        let Some(shell) = find_program(&probe_path, spec.program) else {
            report.add_state(spec.name, DoctorCheckState::Skip, Vec::new());
            continue;
        };
        match run_shell_probe(
            &shell,
            spec.args,
            &home,
            &probe_path,
            bash_env.as_deref(),
            spec.env,
        ) {
            Ok(bytes) => match last_line_path(&bytes) {
                Some(candidate)
                    if is_wrapper_path(&candidate, &wrapper, &paths.current_exe) =>
                {
                    report.add_state(spec.name, DoctorCheckState::Ok, Vec::new());
                }
                Some(candidate) => report.add_state(
                    spec.name,
                    DoctorCheckState::Fail,
                    vec![format!(
                        "{} resolved {} instead of the Flash wrapper; use `flash run -- <agent>` or run `sudo flash setup --system`",
                        spec.name,
                        candidate.display()
                    )],
                ),
                None => report.add_state(
                    spec.name,
                    DoctorCheckState::Fail,
                    vec![format!(
                        "{} resolved no git on PATH; install Git or run `flash setup`",
                        spec.name
                    )],
                ),
            },
            Err(error) => report.add_state(
                spec.name,
                DoctorCheckState::Fail,
                vec![format!("{} probe failed: {error}", spec.name)],
            ),
        }
    }
    check_current_bash_env(paths, report);
}

fn check_current_bash_env(paths: &SetupPaths, report: &mut DoctorReport) {
    let name = "BASH_ENV in current environment";
    let env_path = paths.flash_home.join("env.sh");
    match std::env::var_os("BASH_ENV") {
        Some(value) if !value.is_empty() => {
            let configured = PathBuf::from(value);
            if same_path(&configured, &env_path) {
                report.add_state(name, DoctorCheckState::Ok, Vec::new());
            } else {
                report.add_state(
                    name,
                    DoctorCheckState::Warn,
                    vec![format!(
                        "BASH_ENV points to {}, not {}; reload the shell (`exec $SHELL -l`) or use `flash run -- <agent>`",
                        configured.display(),
                        env_path.display()
                    )],
                );
            }
        }
        _ => report.add_state(
            name,
            DoctorCheckState::Warn,
            vec![
                "BASH_ENV is not set in this environment; non-interactive bash children launched from a GUI, cron or fresh environment will bypass the wrapper unless a system wrapper is installed or you use `flash run`"
                    .to_string(),
            ],
        ),
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    left == right
        || fs::canonicalize(left)
            .ok()
            .zip(fs::canonicalize(right).ok())
            .is_some_and(|(left, right)| left == right)
}

fn probe_path(paths: &SetupPaths, current_path: Option<&OsStr>) -> OsString {
    let wrapper_dir = paths.flash_home.join("bin");
    let wrapper_canonical = fs::canonicalize(&wrapper_dir).ok();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(path) = current_path {
        for dir in std::env::split_paths(path) {
            if dir.as_os_str().is_empty() || dir == wrapper_dir {
                continue;
            }
            if let Some(canonical) = &wrapper_canonical
                && fs::canonicalize(&dir).ok().as_ref() == Some(canonical)
            {
                continue;
            }
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    if dirs.is_empty() {
        dirs = default_path_dirs();
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| default_path_os())
}

/// Build a child-shell PATH for an image/runtime whose PATH is configured
/// outside per-user shell startup files. Keep the wrapper directory from the
/// environment, then append standard directories so `bash`, `sh`, and other
/// available shells can still be located when PATH contains only the wrapper.
fn probe_path_with_wrapper(paths: &SetupPaths, current_path: Option<&OsStr>) -> OsString {
    let mut dirs: Vec<PathBuf> = current_path
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect();
    for dir in default_path_dirs() {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    if dirs.is_empty() {
        dirs.push(paths.flash_home.join("bin"));
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| default_path_os())
}

fn default_path_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        ["/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"]
            .into_iter()
            .map(PathBuf::from)
            .collect()
    }
    #[cfg(not(target_os = "macos"))]
    {
        [
            "/usr/local/sbin",
            "/usr/local/bin",
            "/usr/sbin",
            "/usr/bin",
            "/sbin",
            "/bin",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect()
    }
}

fn default_path_os() -> OsString {
    #[cfg(target_os = "macos")]
    {
        OsString::from("/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin")
    }
    #[cfg(not(target_os = "macos"))]
    {
        OsString::from("/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
    }
}

fn find_program(path_env: &OsStr, name: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(path_env) {
        let candidate = if dir.as_os_str().is_empty() {
            PathBuf::from(name)
        } else {
            dir.join(name)
        };
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn run_shell_probe(
    shell: &Path,
    args: &[&str],
    home: &Path,
    path_env: &OsStr,
    bash_env: Option<&OsStr>,
    extra_env: &[(&str, &str)],
) -> Result<Vec<u8>, String> {
    let mut command = Command::new(shell);
    command
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", path_env)
        .env("TERM", "dumb")
        .env("LANG", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in ["USER", "LOGNAME"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    if let Some(value) = bash_env {
        command.env("BASH_ENV", value);
    }
    command.envs(extra_env.iter().copied());
    // Fish reads its configuration from here; without it a probe could pass
    // while the person's shells read a different folder.
    if shell.file_name() == Some(OsStr::new("fish"))
        && let Some(value) = std::env::var_os("XDG_CONFIG_HOME")
    {
        command.env("XDG_CONFIG_HOME", value);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot run {}: {error}", shell.display()))?;
    let stdout = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_end(&mut bytes);
        }
        bytes
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(reader.join().unwrap_or_default()),
            Ok(None) if started.elapsed() >= PROBE_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!("timed out after {} s", PROBE_TIMEOUT.as_secs()));
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!("cannot wait for {}: {error}", shell.display()));
            }
        }
    }
}

fn last_line_path(bytes: &[u8]) -> Option<PathBuf> {
    for line in bytes.split(|byte| *byte == b'\n').rev() {
        let trimmed = trim_newline(line);
        if !trimmed.is_empty() {
            return path_from_bytes(trimmed).ok();
        }
    }
    None
}

fn is_wrapper_path(candidate: &Path, wrapper: &Path, current_exe: &Path) -> bool {
    if candidate == wrapper {
        return true;
    }
    let candidate = fs::canonicalize(candidate).ok();
    let wrapper = fs::canonicalize(wrapper).ok();
    let current = fs::canonicalize(current_exe).ok();
    candidate.is_some_and(|path| Some(&path) == wrapper.as_ref() || Some(&path) == current.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn executable(path: &Path) {
        fs::write(path, b"#!/bin/sh\nexit 0\n").expect("write executable");
        let mut permissions = fs::metadata(path).expect("metadata").permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o755);
        }
        fs::set_permissions(path, permissions).expect("chmod executable");
    }

    #[test]
    fn probe_path_removes_wrapper_and_duplicates() {
        let temp = tempdir().expect("temp dir");
        let paths = SetupPaths {
            flash_home: temp.path().join("flash-home"),
            real_git: temp.path().join("real-git"),
            current_exe: temp.path().join("flash"),
            shell_files: Vec::new(),
        };
        let wrapper = paths.flash_home.join("bin");
        let path_env = std::env::join_paths([
            &wrapper,
            Path::new("/usr/bin"),
            Path::new("/usr/bin"),
            Path::new("/bin"),
        ])
        .expect("join PATH");
        let probed = probe_path(&paths, Some(path_env.as_os_str()));
        let dirs: Vec<PathBuf> = std::env::split_paths(&probed).collect();
        assert_eq!(dirs, vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")]);
    }

    #[test]
    fn probe_path_falls_back_when_only_wrapper_is_set() {
        let temp = tempdir().expect("temp dir");
        let paths = SetupPaths {
            flash_home: temp.path().join("flash-home"),
            real_git: temp.path().join("real-git"),
            current_exe: temp.path().join("flash"),
            shell_files: Vec::new(),
        };
        let wrapper = paths.flash_home.join("bin");
        let probed = probe_path(&paths, Some(wrapper.as_os_str()));
        assert!(std::env::split_paths(&probed).next().is_some());
    }

    #[test]
    fn container_probe_path_preserves_the_image_wrapper_path() {
        let temp = tempdir().expect("temp dir");
        let paths = SetupPaths {
            flash_home: temp.path().join("flash-home"),
            real_git: temp.path().join("real-git"),
            current_exe: temp.path().join("flash"),
            shell_files: Vec::new(),
        };
        let wrapper = paths.flash_home.join("bin");
        let path_env = std::env::join_paths([&wrapper, Path::new("/usr/bin"), Path::new("/bin")])
            .expect("join PATH");
        let probed = probe_path_with_wrapper(&paths, Some(path_env.as_os_str()));
        let dirs: Vec<PathBuf> = std::env::split_paths(&probed).collect();
        assert_eq!(dirs[0], wrapper);
        assert!(dirs.contains(&PathBuf::from("/usr/bin")));
        assert!(dirs.contains(&PathBuf::from("/bin")));
    }

    #[test]
    fn an_sshd_style_probe_exists_and_sets_the_variables_bash_looks_for() {
        let ssh = PROBES
            .iter()
            .find(|spec| spec.env.iter().any(|(name, _)| *name == "SSH_CLIENT"))
            .expect("an ssh-style probe");
        assert_eq!(ssh.program, "bash");
        assert_eq!(ssh.args, ["-c", "command -v git"]);
        assert!(
            PROBES
                .iter()
                .filter(|spec| spec.env.is_empty())
                .all(|spec| spec.name != ssh.name)
        );
    }

    #[test]
    fn probe_environment_reaches_the_shell_and_nothing_else_leaks_in() {
        let temp = tempdir().expect("temp dir");
        let output = run_shell_probe(
            Path::new("/bin/sh"),
            &[
                "-c",
                "printf '%s|%s' \"$SSH_CLIENT\" \"${FLASH_PROBE_LEAK:-}\"",
            ],
            temp.path(),
            OsStr::new("/usr/bin:/bin"),
            None,
            &[("SSH_CLIENT", "127.0.0.1 40000 22")],
        )
        .expect("run probe");
        assert_eq!(output, b"127.0.0.1 40000 22|");
    }

    #[test]
    fn system_wrapper_symlink_counts_as_wrapper() {
        let temp = tempdir().expect("temp dir");
        let flash = temp.path().join("flash");
        executable(&flash);
        let system_dir = temp.path().join("system-bin");
        fs::create_dir_all(&system_dir).expect("create dir");
        let system_git = system_dir.join("git");
        std::os::unix::fs::symlink(&flash, &system_git).expect("symlink");
        let wrapper = temp.path().join("flash-home/bin/git");
        assert!(is_wrapper_path(&system_git, &wrapper, &flash));
    }
}
