#![forbid(unsafe_code)]

//! Setup edits files that belong to the user. Their permissions, and the
//! permissions of the folders around them, must stay as they were.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use flash_cli::setup::{SetupPaths, setup_machine, shell_files_for};
use tempfile::tempdir;

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("set mode");
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o7777
}

fn paths(root: &Path, user_home: &Path) -> SetupPaths {
    SetupPaths {
        flash_home: root.join("flash-home"),
        real_git: PathBuf::from("/usr/bin/git"),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files_for(user_home),
    }
}

#[test]
fn setup_keeps_the_permissions_of_user_files_and_folders() {
    let temp = tempdir().expect("tempdir");
    let home = temp.path().join("user");
    let fish = home.join(".config/fish/conf.d");
    fs::create_dir_all(&fish).expect("fish dir");
    let bashrc = home.join(".bashrc");
    let profile = home.join(".profile");
    for (path, bits) in [(&bashrc, 0o644), (&profile, 0o664)] {
        fs::write(path, "# mine\n").expect("write");
        set_mode(path, bits);
    }
    set_mode(&home, 0o2775);
    set_mode(&fish, 0o755);
    // What an ordinary new file gets under this umask.
    let plain = temp.path().join("plain");
    fs::write(&plain, "").expect("plain");

    let paths = paths(temp.path(), &home);
    setup_machine(&paths).expect("setup");

    assert_eq!(mode(&home), 0o2775, "home folder");
    assert_eq!(mode(&fish), 0o755, "fish folder");
    assert_eq!(mode(&bashrc), 0o644, ".bashrc");
    assert_eq!(mode(&profile), 0o664, ".profile");
    assert_eq!(mode(&home.join(".zshrc")), mode(&plain), "new shell file");
    assert_eq!(mode(&paths.flash_home), 0o700, "Flash home stays private");
    assert_eq!(mode(&paths.flash_home.join("env.sh")), 0o600);
}
