#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::setup::{
    DoctorCheckState, SetupPaths, doctor_machine, setup_machine, shell_files_for,
};
use tempfile::tempdir;

fn paths(root: &Path, user_home: &Path) -> SetupPaths {
    SetupPaths {
        flash_home: root.join("flash home's"),
        real_git: PathBuf::from("/usr/bin/git"),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files_for(user_home),
    }
}

#[test]
fn no_fish_files_without_a_fish_config_directory() {
    let temp = tempdir().expect("tempdir");
    let home = temp.path().join("user");
    fs::create_dir_all(&home).expect("home");
    setup_machine(&paths(temp.path(), &home)).expect("setup");
    assert!(!home.join(".config").exists());
}

#[test]
fn a_fish_user_gets_the_wrapper_first_on_path() {
    let temp = tempdir().expect("tempdir");
    let home = temp.path().join("user");
    fs::create_dir_all(home.join(".config/fish")).expect("fish dir");
    let paths = paths(temp.path(), &home);
    setup_machine(&paths).expect("setup");
    let hook = home.join(".config/fish/conf.d/flash.fish");
    let first = fs::read(&hook).expect("fish hook");
    setup_machine(&paths).expect("second setup");
    assert_eq!(
        first,
        fs::read(&hook).expect("fish hook"),
        "setup is idempotent"
    );

    if Command::new("fish").arg("--version").output().is_err() {
        assert!(
            std::env::var_os("FLASH_REQUIRE_FISH").is_none(),
            "fish is required"
        );
        eprintln!("fish is not installed; skipping the live shell check");
        return;
    }
    for mode in ["-c", "-lc"] {
        let output = Command::new("fish")
            .args([
                mode,
                "command -v git; echo $BASH_ENV; bash -c 'command -v git'",
            ])
            .env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("run fish");
        let text = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<&str> = text.lines().collect();
        let wrapper = paths.flash_home.join("bin/git").display().to_string();
        let env = paths.flash_home.join("env.sh").display().to_string();
        assert_eq!(
            lines,
            [wrapper.as_str(), env.as_str(), wrapper.as_str()],
            "{mode}"
        );
    }
    let report = doctor_machine(&paths, None);
    let check = report
        .checks
        .iter()
        .find(|check| check.name == "Shell hooks");
    assert_eq!(check.expect("hooks check").state, DoctorCheckState::Ok);
}
