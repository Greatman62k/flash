#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::setup::{SetupPaths, setup_machine, shell_files_for};
use tempfile::tempdir;

fn find_git() -> PathBuf {
    let current = fs::canonicalize(env!("CARGO_BIN_EXE_flash")).ok();
    let path = std::env::var_os("PATH").expect("PATH is set");
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("git");
        if !candidate.is_file() {
            continue;
        }
        if let Some(current) = &current
            && fs::canonicalize(&candidate).ok().as_ref() == Some(current)
        {
            continue;
        }
        if let Ok(target) = fs::read_link(&candidate)
            && target.file_stem() == Some(OsStr::new("flash"))
        {
            continue;
        }
        return candidate;
    }
    panic!("real git not found on PATH");
}

fn setup_for(temp: &tempfile::TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let home = temp.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    let flash_home = temp.path().join("flash-home");
    let paths = SetupPaths {
        flash_home: flash_home.clone(),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files_for(&home),
    };
    setup_machine(&paths).expect("setup machine");
    (home, flash_home, temp.path().join("work"))
}

fn flash_run(home: &Path, flash_home: &Path, args: &[&str]) -> std::process::Output {
    let work = home.parent().expect("parent").join("work");
    fs::create_dir_all(&work).expect("create work");
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(work)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", flash_home)
        .arg("run")
        .arg("--")
        .args(args)
        .output()
        .expect("run flash run")
}

#[test]
fn run_sets_path_bash_env_and_flash_home() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, _work) = setup_for(&temp);
    let output = flash_run(
        &home,
        &flash_home,
        &[
            "bash",
            "-c",
            "printf '%s\\n' \"$(command -v git)\" \"$BASH_ENV\" \"$FLASH_HOME\"",
        ],
    );
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    assert_eq!(lines[0], flash_home.join("bin/git").display().to_string());
    assert_eq!(lines[1], flash_home.join("env.sh").display().to_string());
    assert_eq!(lines[2], flash_home.display().to_string());

    let sh = flash_run(&home, &flash_home, &["sh", "-c", "command -v git"]);
    assert!(sh.status.success());
    assert_eq!(
        String::from_utf8_lossy(&sh.stdout).trim(),
        flash_home.join("bin/git").display().to_string()
    );
}

#[test]
fn run_dedupes_wrapper_directory_in_path() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, _work) = setup_for(&temp);
    let work = home.parent().expect("parent").join("work");
    fs::create_dir_all(&work).expect("create work");
    let bin = flash_home.join("bin");
    let path_env = std::env::join_paths([
        bin.as_path(),
        Path::new("/usr/bin"),
        bin.as_path(),
        Path::new("/bin"),
    ])
    .expect("join PATH");
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&work)
        .env_clear()
        .env("HOME", &home)
        .env("PATH", path_env)
        .env("FLASH_HOME", &flash_home)
        .args(["run", "--", "sh", "-c", "printf '%s' \"$PATH\""])
        .output()
        .expect("run flash run");
    assert!(output.status.success());
    let path = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        path.matches(&bin.display().to_string()).count(),
        1,
        "{path}"
    );
}

#[test]
fn run_preserves_exit_code_and_arguments() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, _work) = setup_for(&temp);
    let code = flash_run(&home, &flash_home, &["sh", "-c", "exit 7"]);
    assert_eq!(code.status.code(), Some(7));

    let args = flash_run(&home, &flash_home, &["printf", "%s|%s\\n", "a b", "c"]);
    assert!(args.status.success());
    assert_eq!(String::from_utf8_lossy(&args.stdout), "a b|c\n");

    let missing = flash_run(&home, &flash_home, &["/nonexistent/flash-test-command"]);
    assert_eq!(missing.status.code(), Some(127));
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("cannot run"),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
}

#[test]
fn run_requires_setup() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("home");
    let flash_home = temp.path().join("missing-flash-home");
    fs::create_dir_all(&home).expect("create home");
    let output = flash_run(&home, &flash_home, &["echo", "hi"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("flash setup"), "{stderr}");
}
