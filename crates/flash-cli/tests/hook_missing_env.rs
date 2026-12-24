#![forbid(unsafe_code)]

//! The sh, bash and zsh hook when `env.sh` is gone.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use flash_cli::setup::{SetupPaths, setup_machine};
use tempfile::tempdir;

/// Each shell that reads a POSIX hook, with the arguments that select its mode.
const SHELLS: [&[&str]; 4] = [&["sh"], &["bash"], &["bash", "--posix"], &["zsh", "-f"]];

fn real_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .expect("git on PATH")
}

#[test]
fn a_missing_env_sh_is_skipped_quietly() {
    let temp = tempdir().expect("tempdir");
    // A space in the path checks that both uses of it are quoted.
    let home = temp.path().join("a user");
    fs::create_dir_all(&home).expect("home");
    let paths = SetupPaths {
        flash_home: home.join("flash home"),
        real_git: real_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: vec![home.join(".profile")],
    };
    setup_machine(&paths).expect("setup");
    let script = ". \"$HOME/.profile\"\nprintf '%s' \"$PATH\"\n";

    let run = |shell: &[&str]| {
        Command::new(shell[0])
            .args(&shell[1..])
            .args(["-c", script])
            .env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .output()
    };
    let shells: Vec<&[&str]> = SHELLS
        .into_iter()
        .filter(|shell| run(shell).is_ok())
        .collect();
    assert!(!shells.is_empty(), "no POSIX shell found");

    let bin = paths.flash_home.join("bin").display().to_string();
    for shell in &shells {
        let output = run(shell).expect("run shell");
        let path = String::from_utf8_lossy(&output.stdout);
        assert!(
            path.starts_with(&bin),
            "{shell:?} did not load env.sh: {path}"
        );
    }

    fs::remove_file(paths.flash_home.join("env.sh")).expect("remove env.sh");
    for shell in &shells {
        let output = run(shell).expect("run shell");
        assert!(output.status.success(), "{shell:?}: {output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{shell:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "/usr/bin:/bin");
    }
}
