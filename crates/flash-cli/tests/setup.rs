#![forbid(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
#[cfg(not(target_os = "macos"))]
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use flash_cli::project;
use flash_cli::project::vault_path;
use flash_cli::setup::{SetupPaths, doctor_machine, setup_machine};
use flash_engine::Vault;
use flash_engine::history;
use flash_engine::watch::WatcherStatus;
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

fn git(dir: &Path, args: &[&str]) {
    let flash_home = dir
        .parent()
        .map(|parent| parent.join("flash-home"))
        .unwrap_or_else(|| dir.join(".flash-home"));
    let output = Command::new(find_git())
        .env("FLASH_HOME", flash_home)
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).expect("create repo");
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "flash@example.com"]);
    git(dir, &["config", "user.name", "Flash Test"]);
}

fn shell_files(home: &Path) -> Vec<PathBuf> {
    flash_cli::setup::shell_files_for(home)
}

fn write_executable(path: &Path, contents: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, contents).expect("write executable");
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod executable");
}

fn setup_machine_for(temp: &tempfile::TempDir) -> (PathBuf, SetupPaths) {
    let home = temp.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    let flash_home = temp.path().join("flash-home");
    let paths = SetupPaths {
        flash_home: flash_home.clone(),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files(&home),
    };
    setup_machine(&paths).expect("setup machine");
    (flash_home, paths)
}

#[test]
fn setup_creates_wrapper_and_is_idempotent() {
    let temp = tempdir().expect("temp dir");
    let (flash_home, paths) = setup_machine_for(&temp);
    let wrapper = flash_home.join("bin/git");
    assert_eq!(
        fs::read_link(&wrapper).expect("read wrapper"),
        paths.current_exe
    );
    assert_eq!(
        fs::read(flash_home.join("real-git")).expect("read real git"),
        paths.real_git.as_os_str().as_bytes()
    );
    for file in &paths.shell_files {
        let content = fs::read_to_string(file).expect("read shell file");
        assert!(content.contains("# >>> flash >>>"));
    }

    let path_env = std::env::join_paths([flash_home.join("bin")]).expect("join PATH");
    let report = doctor_machine(&paths, Some(path_env.as_os_str()));
    assert!(report.problems.is_empty(), "{:?}", report.problems);

    setup_machine(&paths).expect("setup again");
    for file in &paths.shell_files {
        let content = fs::read_to_string(file).expect("read shell file");
        assert_eq!(content.matches("# >>> flash >>>").count(), 1);
    }
}

#[test]
fn setup_and_auto_enroll_protect_the_first_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("tracked.txt"), b"tracked").expect("write tracked");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");

    let (flash_home, _paths) = setup_machine_for(&temp);
    let wrapper = flash_home.join("bin/git");
    let output = Command::new(&wrapper)
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    assert!(
        output.status.success(),
        "guarded git failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!workspace.join("keep.txt").exists());

    let undo = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo");
    assert!(
        undo.status.success(),
        "undo failed: {}",
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("keep.txt")).expect("read recovered"),
        b"keep"
    );
}

fn run_on_without_a_daemon(temp: &tempfile::TempDir, flash_home: &Path) -> std::process::Output {
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", flash_home)
        .arg("on")
        .output()
        .expect("run flash on")
}

/// The baseline is saved and guarded Git commands checkpoint, but nothing
/// watches the files. That is `flash status` exit 4, so `flash on` says the
/// same instead of the generic 1 that also means "nothing was saved".
#[test]
fn on_without_a_daemon_exits_4_when_the_guard_wrapper_is_installed() {
    let temp = tempdir().expect("temp dir");
    let (flash_home, _paths) = setup_machine_for(&temp);
    let on = run_on_without_a_daemon(&temp, &flash_home);
    assert_eq!(on.status.code(), Some(4), "{on:?}");
    let stdout = String::from_utf8_lossy(&on.stdout);
    assert!(
        stdout.contains("baseline saved; watcher not active"),
        "{stdout}"
    );
    assert!(!stdout.contains("flash: protecting"), "{stdout}");
}

#[test]
fn on_without_a_daemon_or_guard_wrapper_still_exits_1() {
    let temp = tempdir().expect("temp dir");
    let (flash_home, _paths) = setup_machine_for(&temp);
    fs::remove_file(flash_home.join("bin/git")).expect("remove wrapper");
    let on = run_on_without_a_daemon(&temp, &flash_home);
    assert_eq!(on.status.code(), Some(1), "{on:?}");
    let stdout = String::from_utf8_lossy(&on.stdout);
    assert!(
        stdout.contains("baseline saved; watcher not active"),
        "{stdout}"
    );
}

#[test]
fn on_and_off_control_project_protection() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (flash_home, _paths) = setup_machine_for(&temp);

    let on = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .arg("on")
        .output()
        .expect("run flash on");
    assert!(!on.status.success());
    let stdout = String::from_utf8_lossy(&on.stdout);
    assert!(
        stdout.contains("baseline saved; watcher not active"),
        "{stdout}"
    );
    assert!(!stdout.contains("flash: protecting"), "{stdout}");
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    assert!(vault_root.is_dir());
    let vault = Vault::open(&vault_root).expect("open vault");
    assert_eq!(history(&vault).expect("history").len(), 1);

    let yes = temp.path().join("yes");
    fs::write(&yes, b"y\n").expect("write answer");
    let off = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .env("FLASH_TEST_TTY", &yes)
        .arg("off")
        .output()
        .expect("run flash off");
    assert!(off.status.success());
    assert!(vault_root.join("DISABLED").is_file());

    let wrapper = flash_home.join("bin/git");
    let clean = Command::new(&wrapper)
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .args(["clean", "-fdx"])
        .output()
        .expect("run disabled guard");
    assert!(clean.status.success());
    assert!(!workspace.join("keep.txt").exists());

    let on_again = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .arg("on")
        .output()
        .expect("run flash on again");
    assert!(!on_again.status.success());
    let stdout = String::from_utf8_lossy(&on_again.stdout);
    assert!(
        stdout.contains("baseline saved; watcher not active"),
        "{stdout}"
    );
    assert!(!stdout.contains("flash: protecting"), "{stdout}");
    assert!(!vault_root.join("DISABLED").exists());
}

#[test]
fn doctor_reports_setup_problems() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    let paths = SetupPaths {
        flash_home: temp.path().join("missing-flash-home"),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files(&home),
    };
    let report = doctor_machine(&paths, Some(&OsString::from("/usr/bin")));
    assert!(!report.problems.is_empty());
}

#[test]
fn doctor_checks_effective_git_path_order() {
    let temp = tempdir().expect("temp dir");
    let (flash_home, paths) = setup_machine_for(&temp);
    let fake_bin = temp.path().join("fake-bin");
    write_executable(&fake_bin.join("git"), b"#!/bin/sh\nexit 0\n");
    let real_git_dir = paths.real_git.parent().expect("real git parent");
    let path_env = |first: &Path| {
        std::env::join_paths([
            first,
            flash_home.join("bin").as_path(),
            fake_bin.as_path(),
            real_git_dir,
        ])
        .expect("join PATH")
    };

    let wrapper_first = path_env(&flash_home.join("bin"));
    let report = doctor_machine(&paths, Some(wrapper_first.as_os_str()));
    assert!(report.problems.is_empty(), "{:?}", report.problems);

    let fake_first = path_env(&fake_bin);
    let report = doctor_machine(&paths, Some(fake_first.as_os_str()));
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("effective git") || problem.contains("wrapper")),
        "{:?}",
        report.problems
    );
}

#[test]
fn doctor_validates_wrapper_target_and_real_git() {
    let temp = tempdir().expect("temp dir");
    let (flash_home, paths) = setup_machine_for(&temp);
    let wrapper = flash_home.join("bin/git");
    let real_git_file = flash_home.join("real-git");

    fs::write(&real_git_file, b"git").expect("write relative real git");
    let report = doctor_machine(&paths, None);
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("not absolute")),
        "{:?}",
        report.problems
    );

    let non_executable = temp.path().join("nonexec-git");
    fs::write(&non_executable, b"#!/bin/sh\nexit 0\n").expect("write non-executable");
    let mut permissions = fs::metadata(&non_executable)
        .expect("metadata")
        .permissions();
    permissions.set_mode(0o644);
    fs::set_permissions(&non_executable, permissions).expect("chmod non-executable");
    fs::write(&real_git_file, non_executable.as_os_str().as_bytes()).expect("write nonexec path");
    let report = doctor_machine(&paths, None);
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("not executable")),
        "{:?}",
        report.problems
    );

    fs::write(&real_git_file, wrapper.as_os_str().as_bytes()).expect("write wrapper path");
    let report = doctor_machine(&paths, None);
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("Flash wrapper")),
        "{:?}",
        report.problems
    );

    fs::remove_file(&wrapper).expect("remove wrapper");
    std::os::unix::fs::symlink(temp.path().join("missing-flash"), &wrapper)
        .expect("create broken wrapper");
    let report = doctor_machine(&paths, None);
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("wrapper")),
        "{:?}",
        report.problems
    );
}

#[test]
fn setup_exports_flash_home_and_updates_shell_hook() {
    let temp = tempdir().expect("temp dir");
    let (flash_home, paths) = setup_machine_for(&temp);
    let env_path = flash_home.join("env.sh");
    let env_contents = fs::read(&env_path).expect("read env.sh");
    assert!(
        env_contents
            .windows(b"export FLASH_HOME=".len())
            .any(|window| window == b"export FLASH_HOME="),
        "{}",
        String::from_utf8_lossy(&env_contents)
    );
    let env_text = String::from_utf8_lossy(&env_contents);
    assert!(
        env_text.contains(&format!("'{}'", flash_home.display())),
        "{env_text}"
    );

    let bashrc = paths
        .shell_files
        .iter()
        .find(|path| path.ends_with(".bashrc"))
        .expect("bashrc");
    let content = fs::read_to_string(bashrc).expect("read bashrc");
    assert!(
        content.contains(&format!(". '{}'", env_path.display())),
        "{content}"
    );
    assert!(
        content.contains(&format!("export BASH_ENV='{}'", env_path.display())),
        "{content}"
    );

    let second_home = temp.path().join("second-flash-home");
    let second_paths = SetupPaths {
        flash_home: second_home.clone(),
        real_git: paths.real_git.clone(),
        current_exe: paths.current_exe.clone(),
        shell_files: paths.shell_files.clone(),
    };
    setup_machine(&second_paths).expect("setup second home");
    let content = fs::read_to_string(bashrc).expect("read updated bashrc");
    let second_env = second_home.join("env.sh");
    assert_eq!(content.matches("# >>> flash >>>").count(), 1);
    assert!(
        content.contains(&format!(". '{}'", second_env.display())),
        "{content}"
    );
    assert!(
        !content.contains(&format!(". '{}'", env_path.display())),
        "{content}"
    );

    let path_env = std::env::join_paths([
        second_home.join("bin").as_path(),
        second_paths.real_git.parent().expect("real git parent"),
    ])
    .expect("join PATH");
    let report = doctor_machine(&second_paths, Some(path_env.as_os_str()));
    assert!(report.problems.is_empty(), "{:?}", report.problems);
}

fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[test]
fn env_file_does_not_stack_path_and_handles_glob_paths() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    let flash_home = temp.path().join("flash-*[x]-home");
    let paths = SetupPaths {
        flash_home: flash_home.clone(),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files(&home),
    };
    setup_machine(&paths).expect("setup machine");
    let env_path = flash_home.join("env.sh");
    let bin = flash_home.join("bin");
    let bin_text = bin.display().to_string();

    let script = format!(
        ". '{}'; . '{}'; printf '%s' \"$PATH\"",
        env_path.display(),
        env_path.display()
    );
    let output = Command::new("sh")
        .args(["-c", &script])
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("run sh");
    assert!(output.status.success());
    let path = String::from_utf8_lossy(&output.stdout);
    assert_eq!(path.matches(&bin_text).count(), 1, "{path}");

    let reordered = format!(
        "PATH=\"/usr/bin:{}:/bin\"; . '{}'; printf '%s' \"$PATH\"",
        bin.display(),
        env_path.display()
    );
    let output = Command::new("sh")
        .args(["-c", &reordered])
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("run sh");
    assert!(output.status.success());
    let path = String::from_utf8_lossy(&output.stdout);
    assert!(path.starts_with(&bin_text), "{path}");
    assert_eq!(path.matches(&bin_text).count(), 2, "{path}");

    let login = Command::new("bash")
        .args(["-lc", "printf '%s' \"$PATH\""])
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "dumb")
        .output()
        .expect("run login bash");
    assert!(login.status.success());
    let login_path = String::from_utf8_lossy(&login.stdout);
    assert_eq!(login_path.matches(&bin_text).count(), 1, "{login_path}");

    let nested = Command::new("bash")
        .args(["-lc", "bash -c 'printf \"%s\" \"$PATH\"'"])
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "dumb")
        .output()
        .expect("run nested bash");
    assert!(nested.status.success());
    let nested_path = String::from_utf8_lossy(&nested.stdout);
    assert_eq!(nested_path.matches(&bin_text).count(), 1, "{nested_path}");

    if let Some(zsh) = find_program("zsh") {
        let output = Command::new(zsh)
            .args(["-lc", "command -v git"])
            .env_clear()
            .env("HOME", &home)
            .env("PATH", "/usr/bin:/bin")
            .env("TERM", "dumb")
            .output()
            .expect("run login zsh");
        assert!(output.status.success());
        let resolved = String::from_utf8_lossy(&output.stdout);
        assert!(
            resolved.trim().ends_with("/bin/git") && resolved.contains(&bin_text),
            "zsh -lc resolved {resolved:?}"
        );
    }
}

#[test]
fn setup_supports_bash_profile_and_bash_login() {
    for login_file in [".bash_profile", ".bash_login"] {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("home");
        fs::create_dir_all(&home).expect("create home");
        fs::write(home.join(login_file), b"# user login file\n").expect("write login file");
        let flash_home = temp.path().join("flash-home");
        let paths = SetupPaths {
            flash_home: flash_home.clone(),
            real_git: find_git(),
            current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
            shell_files: flash_cli::setup::shell_files_for(&home),
        };
        setup_machine(&paths).expect("setup machine");
        let content = fs::read_to_string(home.join(login_file)).expect("read login file");
        assert!(
            content.contains("# >>> flash >>>"),
            "{login_file}: {content}"
        );
        assert!(
            content.contains(&format!(". '{}'", flash_home.join("env.sh").display())),
            "{login_file}: {content}"
        );
        assert!(
            !home.join(".profile").exists(),
            "setup must not create .profile when {login_file} exists"
        );
    }
}

#[test]
fn setup_preserves_non_utf8_shell_content_and_paths_where_supported() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    let bashrc = home.join(".bashrc");
    fs::write(&bashrc, b"# non-utf8 \xff comment\n").expect("write non-utf8 shell file");
    // Darwin filesystems reject invalid UTF-8 path bytes (EILSEQ), so verify
    // raw path preservation only where the filesystem can create that fixture.
    #[cfg(not(target_os = "macos"))]
    let flash_home = temp
        .path()
        .join(OsString::from_vec(b"flash-\xff-home".to_vec()));
    #[cfg(target_os = "macos")]
    let flash_home = temp.path().join("flash-home");
    let paths = SetupPaths {
        flash_home: flash_home.clone(),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: flash_cli::setup::shell_files_for(&home),
    };
    setup_machine(&paths).expect("setup with non-utf8 paths");

    #[cfg(not(target_os = "macos"))]
    {
        let env_contents = fs::read(flash_home.join("env.sh")).expect("read env.sh");
        let expected_path = flash_home.join("bin");
        assert!(
            env_contents
                .windows(expected_path.as_os_str().as_bytes().len())
                .any(|window| window == expected_path.as_os_str().as_bytes()),
            "env.sh lost raw path bytes"
        );
    }
    let shell_contents = fs::read(&bashrc).expect("read bashrc");
    assert!(shell_contents.starts_with(b"# non-utf8 \xff comment\n"));
    assert!(
        shell_contents
            .windows(b"# >>> flash >>>".len())
            .any(|window| window == b"# >>> flash >>>")
    );
    assert!(
        !shell_contents.contains(&0xef),
        "replacement character written"
    );

    let path_env = std::env::join_paths([
        flash_home.join("bin").as_path(),
        paths.real_git.parent().expect("real git parent"),
    ])
    .expect("join PATH");
    let report = doctor_machine(&paths, Some(path_env.as_os_str()));
    assert!(report.problems.is_empty(), "{:?}", report.problems);
}

#[test]
fn doctor_groups_checks_and_attributes_env_problem() {
    let temp = tempdir().expect("temp dir");
    let (flash_home, paths) = setup_machine_for(&temp);
    let path_env = std::env::join_paths([
        flash_home.join("bin").as_path(),
        paths.real_git.parent().expect("real git parent"),
    ])
    .expect("join PATH");
    let report = doctor_machine(&paths, Some(path_env.as_os_str()));
    let names: Vec<&str> = report.checks.iter().map(|check| check.name).collect();
    assert_eq!(
        names,
        vec![
            "Git wrapper",
            "Real Git path",
            "Shell environment file",
            "Shell hooks",
            "Git on PATH",
            "Free disk space",
        ]
    );
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert!(report.checks.iter().all(|check| check.problems.is_empty()));

    fs::write(flash_home.join("env.sh"), b"stale env\n").expect("write stale env");
    let report = doctor_machine(&paths, Some(path_env.as_os_str()));
    let env_check = report
        .checks
        .iter()
        .find(|check| check.name == "Shell environment file")
        .expect("env check");
    assert!(
        env_check
            .problems
            .iter()
            .any(|problem| problem.contains("outdated")),
        "{:?}",
        env_check.problems
    );
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("outdated")),
        "{:?}",
        report.problems
    );
    let wrapper_check = report
        .checks
        .iter()
        .find(|check| check.name == "Git wrapper")
        .expect("wrapper check");
    assert!(wrapper_check.problems.is_empty());
}

#[test]
fn doctor_reports_outdated_shell_hook_content() {
    let temp = tempdir().expect("temp dir");
    let (_flash_home, paths) = setup_machine_for(&temp);
    let bashrc = paths
        .shell_files
        .iter()
        .find(|path| path.ends_with(".bashrc"))
        .expect("bashrc");
    let content = fs::read_to_string(bashrc).expect("read bashrc");
    let stale = content.replace("export BASH_ENV=", "export OLD_BASH_ENV=");
    fs::write(bashrc, stale).expect("write stale hook");
    let report = doctor_machine(&paths, None);
    assert!(
        report
            .problems
            .iter()
            .any(|problem| problem.contains("outdated Flash hook")),
        "{:?}",
        report.problems
    );
}

struct DaemonGuard(std::process::Child);

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn current_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}

#[test]
fn on_reports_protecting_only_after_daemon_reconciliation() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (flash_home, _paths) = setup_machine_for(&temp);

    let daemon = Command::new(env!("CARGO_BIN_EXE_flash"))
        .env("FLASH_HOME", &flash_home)
        .arg("daemon")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon");
    let _daemon_guard = DaemonGuard(daemon);

    let deadline = Instant::now() + Duration::from_secs(60);
    while !project::daemon_is_fresh(&flash_home, current_ms(), 2_000) {
        if Instant::now() >= deadline {
            panic!("daemon heartbeat did not become fresh");
        }
        thread::sleep(Duration::from_millis(20));
    }

    let on = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .env("FLASH_ON_WAIT_MS", "60000")
        .arg("on")
        .output()
        .expect("run flash on");
    assert!(
        on.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&on.stdout),
        String::from_utf8_lossy(&on.stderr)
    );
    let stdout = String::from_utf8_lossy(&on.stdout);
    assert!(stdout.contains("flash: protecting"), "{stdout}");

    let again = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .env("FLASH_ON_WAIT_MS", "60000")
        .arg("on")
        .output()
        .expect("run flash on again");
    assert!(
        again.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&again.stdout),
        String::from_utf8_lossy(&again.stderr)
    );
    let stdout = String::from_utf8_lossy(&again.stdout);
    assert!(stdout.contains("flash: protecting"), "{stdout}");
}

#[test]
fn on_reports_scan_only_mode_instead_of_protected() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (flash_home, _paths) = setup_machine_for(&temp);
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    project::write_workspace(&vault_root, &workspace).expect("write workspace");
    project::write_daemon_heartbeat(&flash_home).expect("write daemon heartbeat");
    // No daemon renews it, and the first save can outlast its freshness.
    fs::write(
        flash_home.join("DAEMON"),
        format!(
            "pid={}\nupdated_ms={}\nbackfill=1\n",
            std::process::id(),
            u64::MAX
        ),
    )
    .expect("keep daemon heartbeat fresh");
    let status = WatcherStatus {
        pid: 999_999,
        updated_ms: u64::MAX,
        last_check_ms: u64::MAX,
        last_reconcile_ms: Some(u64::MAX),
        watch_error: Some("watch limit reached".to_string()),
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write watcher status");

    let on = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .env("FLASH_ON_WAIT_MS", "500")
        .arg("on")
        .output()
        .expect("run flash on");
    assert!(!on.status.success());
    let stdout = String::from_utf8_lossy(&on.stdout);
    assert!(stdout.contains("scan-only mode"), "{stdout}");
    assert!(stdout.contains("watch limit reached"), "{stdout}");
    assert!(!stdout.contains("flash: protecting"), "{stdout}");
}

#[test]
fn system_wrapper_installs_idempotently_and_refuses_other_targets() {
    let temp = tempdir().expect("temp dir");
    let system_bin = temp.path().join("system-bin");
    fs::create_dir_all(&system_bin).expect("create system bin");
    let flash = PathBuf::from(env!("CARGO_BIN_EXE_flash"));
    let wrapper = flash_cli::setup::install_system_wrapper(&system_bin, &flash)
        .expect("install system wrapper");
    assert_eq!(wrapper, system_bin.join("git"));
    assert!(
        fs::symlink_metadata(&wrapper)
            .expect("wrapper metadata")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::canonicalize(&wrapper).expect("canonical wrapper"),
        fs::canonicalize(&flash).expect("canonical flash")
    );
    let again = flash_cli::setup::install_system_wrapper(&system_bin, &flash)
        .expect("idempotent system wrapper");
    assert_eq!(again, wrapper);

    let regular_dir = temp.path().join("regular-bin");
    fs::create_dir_all(&regular_dir).expect("create regular dir");
    fs::write(regular_dir.join("git"), b"#!/bin/sh\n").expect("write regular git");
    let error = flash_cli::setup::install_system_wrapper(&regular_dir, &flash)
        .expect_err("regular git must be refused");
    assert!(error.to_string().contains("already exists"), "{error}");

    let other_dir = temp.path().join("other-bin");
    fs::create_dir_all(&other_dir).expect("create other dir");
    std::os::unix::fs::symlink("/bin/sh", other_dir.join("git")).expect("symlink other git");
    let error = flash_cli::setup::install_system_wrapper(&other_dir, &flash)
        .expect_err("other symlink must be refused");
    assert!(error.to_string().contains("points to"), "{error}");
}
