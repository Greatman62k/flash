#![forbid(unsafe_code)]

//! `flash uninstall` removes what setup installed, keeps snapshots unless
//! `--purge`, and refuses to touch anything that is not Flash's.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flash_cli::project::vault_path;
use flash_cli::trust;
use tempfile::{TempDir, tempdir};

fn find_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    let current = fs::canonicalize(env!("CARGO_BIN_EXE_flash")).ok();
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("git");
        if !candidate.is_file() {
            continue;
        }
        if let Ok(resolved) = fs::canonicalize(&candidate) {
            if resolved.file_stem().is_some_and(|name| name == "flash") {
                continue;
            }
            if current.as_ref() == Some(&resolved) {
                continue;
            }
        }
        return fs::canonicalize(&candidate).unwrap_or(candidate);
    }
    panic!("real git not found on PATH");
}

fn write_executable(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, contents).expect("write executable");
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod");
}

struct Fixture {
    temp: TempDir,
    user_home: PathBuf,
    flash_home: PathBuf,
    trust_dir: PathBuf,
    system_trust_dir: PathBuf,
    workspace: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempdir().expect("temp dir");
        let base = fs::canonicalize(temp.path()).expect("canonical temp dir");
        let user_home = base.join("user-home");
        let flash_home = base.join("flash-home");
        let trust_dir = base.join("trust");
        let system_trust_dir = base.join("system-trust");
        let workspace = base.join("repo");
        for dir in [
            &user_home,
            &flash_home,
            &trust_dir,
            &system_trust_dir,
            &workspace,
        ] {
            fs::create_dir_all(dir).expect("create fixture dir");
        }
        let git = find_git();
        for args in [
            &["init", "-b", "main"][..],
            &["config", "user.email", "flash@example.com"][..],
            &["config", "user.name", "Flash Test"][..],
        ] {
            let output = Command::new(&git)
                .arg("-C")
                .arg(&workspace)
                .args(args)
                .output()
                .expect("run git");
            assert!(output.status.success(), "git {args:?} failed");
        }
        fs::write(workspace.join("tracked.txt"), b"tracked").expect("write tracked");
        for args in [&["add", "tracked.txt"][..], &["commit", "-m", "init"][..]] {
            let output = Command::new(&git)
                .arg("-C")
                .arg(&workspace)
                .args(args)
                .output()
                .expect("run git");
            assert!(output.status.success(), "git {args:?} failed");
        }
        Fixture {
            temp,
            user_home,
            flash_home,
            trust_dir,
            system_trust_dir,
            workspace,
        }
    }

    fn command(&self, program: &Path, args: &[&str], path_prefix: Option<&Path>) -> Command {
        let path = match path_prefix {
            Some(extra) => format!("{}:/usr/bin:/bin", extra.display()),
            None => "/usr/bin:/bin".to_string(),
        };
        let mut command = Command::new(program);
        command
            .current_dir(&self.workspace)
            .env_clear()
            .env("HOME", &self.user_home)
            .env("PATH", path)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("FLASH_HOME", &self.flash_home)
            .env("FLASH_TRUST_DIR", &self.trust_dir)
            .env("FLASH_SYSTEM_TRUST_DIR", &self.system_trust_dir)
            .args(args);
        command
    }

    fn flash_with_path(&self, args: &[&str], path_prefix: Option<&Path>) -> Output {
        self.command(Path::new(env!("CARGO_BIN_EXE_flash")), args, path_prefix)
            .output()
            .expect("run flash")
    }

    fn flash(&self, args: &[&str]) -> Output {
        self.flash_with_path(args, None)
    }

    fn flash_tty(&self, answer: &str, args: &[&str]) -> Output {
        self.flash_tty_with_command(answer, args, None, |_| {})
    }

    fn flash_tty_with_command(
        &self,
        answer: &str,
        args: &[&str],
        path_prefix: Option<&Path>,
        configure: impl FnOnce(&mut Command),
    ) -> Output {
        let tty = if answer == "none" {
            PathBuf::from("none")
        } else {
            let path = self.temp.path().join("answer");
            fs::write(&path, answer).expect("write answer");
            path
        };
        let mut command = self.command(Path::new(env!("CARGO_BIN_EXE_flash")), args, path_prefix);
        command.env("FLASH_TEST_TTY", tty);
        configure(&mut command);
        command.output().expect("run flash")
    }

    fn setup_no_service(&self) {
        let out = self.flash(&["setup", "--no-service"]);
        assert_success(&out);
    }

    fn enroll(&self) {
        let wrapper = self.flash_home.join("bin/git");
        fs::write(self.workspace.join("scratch.txt"), b"scratch").expect("write scratch");
        let out = self
            .command(&wrapper, &["clean", "-fdx"], None)
            .output()
            .expect("run guarded git");
        assert_success(&out);
        assert!(self.flash_home.join("projects").is_dir());
        assert!(self.flash_home.join("enrolled").is_dir());
        assert!(self.flash_home.join("events.log").is_file());
    }

    fn shell_files(&self) -> Vec<PathBuf> {
        flash_cli::setup::shell_files_for(&self.user_home)
    }
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn assert_no_flash_hooks(f: &Fixture) {
    for file in f.shell_files() {
        if let Ok(content) = fs::read_to_string(&file) {
            assert!(
                !content.contains("# >>> flash >>>"),
                "{} still has a hook: {content}",
                file.display()
            );
        }
    }
}

#[test]
fn uninstall_removes_integration_and_keeps_snapshots() {
    let f = Fixture::new();
    fs::write(f.user_home.join(".bashrc"), b"export FOO=1\n").expect("write bashrc");
    f.setup_no_service();
    f.enroll();
    assert!(f.flash_home.join("bin/git").is_symlink());
    assert!(f.flash_home.join("run-bin/rm").is_symlink());
    assert!(f.flash_home.join("env.sh").is_file());
    assert!(f.flash_home.join("real-git").is_file());
    assert!(f.flash_home.join("SERVICE_SKIPPED").is_file());
    assert!(f.trust_dir.join("HOME").is_file());
    assert!(f.trust_dir.join("SETUP").is_file());

    let out = f.flash_tty("y\n", &["uninstall"]);
    assert_success(&out);
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!text.contains("uninstalled"), "{text}");
    assert!(text.contains("Flash is still installed."), "{text}");
    assert!(
        text.contains(
            "Run `flash uninstall --binary` or `cargo uninstall flash-cli` to remove the program."
        ),
        "{text}"
    );
    assert!(text.contains("snapshots kept"), "{text}");
    assert!(text.contains("--purge"), "{text}");

    assert!(!f.flash_home.join("bin/git").exists());
    assert!(!f.flash_home.join("run-bin/rm").exists());
    assert!(!f.flash_home.join("run-bin/mv").exists());
    assert!(!f.flash_home.join("env.sh").exists());
    assert!(!f.flash_home.join("real-git").exists());
    assert!(!f.flash_home.join("SERVICE_SKIPPED").exists());
    assert!(!f.trust_dir.join("HOME").exists());
    assert!(!f.trust_dir.join("SETUP").exists());
    assert!(
        trust::registered_home(Some(&f.trust_dir))
            .expect("read")
            .is_none()
    );
    assert_no_flash_hooks(&f);
    assert_eq!(
        fs::read_to_string(f.user_home.join(".bashrc")).expect("read bashrc"),
        "export FOO=1\n"
    );
    assert!(f.flash_home.join("projects").is_dir());
    assert!(f.flash_home.join("enrolled").is_dir());
    assert!(f.flash_home.join("events.log").is_file());
    assert!(
        vault_path(&f.flash_home, &f.workspace)
            .expect("vault")
            .is_dir()
    );

    assert_success(&f.flash_tty("y\n", &["uninstall"]));
    f.setup_no_service();
    assert!(f.flash_home.join("bin/git").is_symlink());
    assert!(f.trust_dir.join("HOME").is_file());
}

#[test]
fn uninstall_keeps_symlinked_dotfiles_and_shell_modes() {
    let f = Fixture::new();
    let target = f.user_home.join("dotfiles/zshrc");
    fs::create_dir_all(target.parent().expect("parent")).expect("create dotfiles");
    fs::write(&target, b"export BAR=2\n").expect("write target");
    symlink(&target, f.user_home.join(".zshrc")).expect("symlink zshrc");
    f.setup_no_service();
    assert!(f.user_home.join(".zshrc").is_symlink());
    assert!(
        fs::read_to_string(&target)
            .expect("read target")
            .contains("# >>> flash >>>")
    );
    let mode_before = fs::metadata(f.user_home.join(".bashrc"))
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;

    assert_success(&f.flash_tty("y\n", &["uninstall"]));

    assert!(f.user_home.join(".zshrc").is_symlink());
    assert_eq!(
        fs::read_to_string(&target).expect("read target"),
        "export BAR=2\n"
    );
    let mode_after = fs::metadata(f.user_home.join(".bashrc"))
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode_before, mode_after,
        "uninstall must keep shell file mode"
    );
}

#[test]
fn uninstall_purge_requires_confirmation_and_removes_only_flash_data() {
    let f = Fixture::new();
    f.setup_no_service();
    f.enroll();
    fs::write(f.flash_home.join("notes.txt"), b"user file").expect("write notes");
    fs::write(f.flash_home.join("events.seen"), b"0").expect("write daemon position");
    fs::write(f.user_home.join("keep.txt"), b"keep").expect("write keep");

    let refused = f.flash_tty("none", &["uninstall", "--purge"]);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("needs a person at a terminal"),
        "{}",
        stderr(&refused)
    );
    assert!(f.flash_home.join("bin/git").exists());
    assert!(f.flash_home.join("projects").exists());
    assert!(f.trust_dir.join("HOME").exists());

    let cancelled = f.flash_tty("n\n", &["uninstall", "--purge"]);
    assert_success(&cancelled);
    assert!(
        format!("{}{}", stdout(&cancelled), stderr(&cancelled)).contains("cancelled"),
        "{}",
        stdout(&cancelled)
    );
    assert!(f.flash_home.join("bin/git").exists());
    assert!(f.flash_home.join("projects").exists());

    let purged = f.flash_tty("y\n", &["uninstall", "--purge"]);
    assert_success(&purged);
    let purged_text = format!("{}{}", stdout(&purged), stderr(&purged));
    assert!(!purged_text.contains("uninstalled"), "{purged_text}");
    assert!(
        purged_text.contains("Flash is still installed."),
        "{purged_text}"
    );
    for name in [
        "bin",
        "run-bin",
        "env.sh",
        "real-git",
        "SERVICE_SKIPPED",
        "projects",
        "enrolled",
        "events.log",
        "events.seen",
        "DAEMON",
        "DAEMON_LOCK",
    ] {
        assert!(!f.flash_home.join(name).exists(), "{name} should be gone");
    }
    assert!(
        f.flash_home.exists(),
        "home with unrelated file must remain"
    );
    assert_eq!(
        fs::read(f.flash_home.join("notes.txt")).expect("read notes"),
        b"user file"
    );
    assert_eq!(
        fs::read(f.user_home.join("keep.txt")).expect("read keep"),
        b"keep"
    );
    assert!(!f.trust_dir.join("HOME").exists());
    assert_no_flash_hooks(&f);
}

#[test]
fn uninstall_purge_removes_the_home_when_nothing_else_is_in_it() {
    let f = Fixture::new();
    f.setup_no_service();
    f.enroll();
    fs::create_dir_all(f.flash_home.join("terminals")).expect("terminals dir");
    fs::write(f.flash_home.join("terminals/session"), "/tmp\n").expect("terminal folders");
    assert_success(&f.flash_tty("y\n", &["uninstall", "--purge", "--yes"]));
    assert!(!f.flash_home.exists());
}

#[test]
fn uninstall_refuses_a_foreign_wrapper_and_changes_nothing() {
    let f = Fixture::new();
    f.setup_no_service();
    let other = f.user_home.join("other-git");
    write_executable(&other, "#!/bin/sh\nexit 0\n");
    fs::remove_file(f.flash_home.join("bin/git")).expect("remove wrapper");
    symlink(&other, f.flash_home.join("bin/git")).expect("foreign wrapper");

    let out = f.flash_tty("y\n", &["uninstall"]);
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains("not the Flash binary"), "{err}");
    assert!(f.flash_home.join("bin/git").is_symlink());
    assert_eq!(
        fs::read_link(f.flash_home.join("bin/git")).expect("link"),
        other
    );
    assert!(f.flash_home.join("env.sh").is_file());
    assert!(f.trust_dir.join("HOME").is_file());
    for file in f.shell_files() {
        if file.ends_with(".bashrc") {
            let content = fs::read_to_string(&file).expect("read bashrc");
            assert!(content.contains("# >>> flash >>>"), "{}", file.display());
        }
    }
}

#[test]
fn uninstall_refuses_a_malformed_shell_block_before_removing_anything() {
    let f = Fixture::new();
    f.setup_no_service();
    let bashrc = f.user_home.join(".bashrc");
    let content = fs::read_to_string(&bashrc).expect("read bashrc");
    fs::write(&bashrc, format!("{content}# >>> flash >>>\n")).expect("break block");

    let out = f.flash_tty("y\n", &["uninstall"]);
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains("malformed"), "{err}");
    assert!(err.contains(".bashrc"), "{err}");
    assert!(f.flash_home.join("bin/git").exists());
    assert!(f.trust_dir.join("HOME").exists());
}

#[test]
fn uninstall_uses_the_registered_home_and_ignores_flash_home() {
    let f = Fixture::new();
    f.setup_no_service();
    let fake = f.temp.path().join("fake-home");
    fs::create_dir_all(&fake).expect("create fake");
    let out = f.flash_tty_with_command("y\n", &["uninstall"], None, |command| {
        command.env("FLASH_HOME", &fake);
    });
    assert_success(&out);
    assert!(!f.flash_home.join("bin/git").exists());
    assert!(!f.trust_dir.join("HOME").exists());
    assert!(fake.exists());
}

#[test]
fn uninstall_clears_registration_when_home_is_the_trust_directory() {
    let f = Fixture::new();
    let mut setup = f.command(
        Path::new(env!("CARGO_BIN_EXE_flash")),
        &["setup", "--no-service"],
        None,
    );
    setup.env("FLASH_TRUST_DIR", &f.flash_home);
    assert_success(&setup.output().expect("run setup"));
    assert_eq!(
        trust::registered_home(Some(&f.flash_home)).expect("registered"),
        Some(f.flash_home.clone())
    );
    let un = f.flash_tty_with_command("y\n", &["uninstall"], None, |command| {
        command.env("FLASH_TRUST_DIR", &f.flash_home);
    });
    assert_success(&un);
    assert!(
        trust::registered_home(Some(&f.flash_home))
            .expect("read")
            .is_none()
    );
    assert!(!f.flash_home.join("real-git").exists());
    assert!(!f.flash_home.join("SETUP").exists());
}

#[test]
fn uninstall_system_home_removes_only_a_matching_pin() {
    let f = Fixture::new();
    let setup = f.flash(&["setup", "--no-service", "--system-home"]);
    assert_success(&setup);
    assert_eq!(
        fs::read_to_string(f.system_trust_dir.join("HOME"))
            .expect("read pin")
            .trim(),
        f.flash_home.display().to_string()
    );
    assert_success(&f.flash_tty("y\n", &["uninstall"]));
    assert!(f.system_trust_dir.join("HOME").is_file());
    assert_success(&f.flash_tty("y\n", &["uninstall", "--system-home"]));
    assert!(!f.system_trust_dir.join("HOME").exists());
}

#[test]
fn registration_check_refuses_a_pointer_for_another_home() {
    let f = Fixture::new();
    let other = f.temp.path().join("other-home");
    fs::create_dir_all(&other).expect("create other");
    fs::write(f.trust_dir.join("HOME"), format!("{}\n", other.display()))
        .expect("write foreign pointer");
    let error = trust::check_unregister_home(Some(&f.trust_dir), &f.flash_home)
        .expect_err("must refuse to remove another home's registration");
    assert!(error.to_string().contains("points to"), "{error}");
    assert!(f.trust_dir.join("HOME").is_file());
}

#[test]
fn a_system_registration_requires_the_system_home_flag() {
    let f = Fixture::new();
    let mut setup = f.command(
        Path::new(env!("CARGO_BIN_EXE_flash")),
        &["setup", "--no-service", "--system-home"],
        None,
    );
    setup.env("FLASH_TRUST_DIR", &f.system_trust_dir);
    assert_success(&setup.output().expect("run setup"));
    let out = f.flash_tty_with_command("y\n", &["uninstall"], None, |command| {
        command.env("FLASH_TRUST_DIR", &f.system_trust_dir);
    });
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--system-home"), "{}", stderr(&out));
    assert!(f.system_trust_dir.join("HOME").is_file());
    assert!(f.flash_home.join("bin/git").exists());
    let ok = f.flash_tty_with_command("y\n", &["uninstall", "--system-home"], None, |command| {
        command.env("FLASH_TRUST_DIR", &f.system_trust_dir);
    });
    assert_success(&ok);
    assert!(!f.system_trust_dir.join("HOME").exists());
    assert!(!f.flash_home.join("bin/git").exists());
}

#[test]
fn uninstall_system_removes_only_the_flash_wrapper() {
    let f = Fixture::new();
    let system_bin = f.temp.path().join("system-bin");
    fs::create_dir_all(&system_bin).expect("create system bin");
    let flash_bin = PathBuf::from(env!("CARGO_BIN_EXE_flash"));
    symlink(&flash_bin, system_bin.join("git")).expect("create system wrapper");
    let mut command = f.command(
        Path::new(env!("CARGO_BIN_EXE_flash")),
        &["uninstall", "--system"],
        None,
    );
    command.env("FLASH_SYSTEM_BIN_DIR", &system_bin);
    assert_success(&command.output().expect("run uninstall"));
    assert!(!system_bin.join("git").exists());

    let mut again = f.command(
        Path::new(env!("CARGO_BIN_EXE_flash")),
        &["uninstall", "--system"],
        None,
    );
    again.env("FLASH_SYSTEM_BIN_DIR", &system_bin);
    assert_success(&again.output().expect("run uninstall"));

    let other = f.temp.path().join("other-git");
    write_executable(&other, "#!/bin/sh\nexit 0\n");
    symlink(&other, system_bin.join("git")).expect("foreign system wrapper");
    let mut foreign = f.command(
        Path::new(env!("CARGO_BIN_EXE_flash")),
        &["uninstall", "--system"],
        None,
    );
    foreign.env("FLASH_SYSTEM_BIN_DIR", &system_bin);
    let out = foreign.output().expect("run uninstall");
    assert!(!out.status.success());
    assert!(system_bin.join("git").is_symlink());
}

#[test]
fn uninstall_purge_refuses_while_a_daemon_holds_the_lock() {
    let f = Fixture::new();
    f.setup_no_service();
    f.enroll();
    let lock_path = f.flash_home.join("DAEMON_LOCK");
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .expect("open lock");
    file.try_lock().expect("hold daemon lock");
    let out = f.flash_tty("y\n", &["uninstall", "--purge", "--yes"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("still running"), "{}", stderr(&out));
    assert!(f.flash_home.join("bin/git").exists());
    assert!(f.flash_home.join("projects").is_dir());
    drop(file);
    assert_success(&f.flash_tty("y\n", &["uninstall", "--purge", "--yes"]));
    assert!(!f.flash_home.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn uninstall_stops_and_removes_the_systemd_user_service() {
    let f = Fixture::new();
    let bin = f.temp.path().join("fakebin");
    let log = f.temp.path().join("systemctl.log");
    write_executable(
        &bin.join("systemctl"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            log.display()
        ),
    );
    let setup = f.flash_with_path(&["setup"], Some(&bin));
    assert_success(&setup);
    let unit = f.user_home.join(".config/systemd/user/flash.service");
    assert!(unit.is_file());
    let uninstall = f.flash_tty_with_command("y\n", &["uninstall"], Some(&bin), |_| {});
    assert_success(&uninstall);
    assert!(!unit.exists());
    let calls = fs::read_to_string(&log).expect("read log");
    assert!(
        calls.contains("--user disable --now flash.service"),
        "{calls}"
    );
    assert!(calls.contains("--user daemon-reload"), "{calls}");
}

#[cfg(target_os = "macos")]
#[test]
fn uninstall_unloads_and_removes_the_launchd_agent() {
    let f = Fixture::new();
    let bin = f.temp.path().join("fakebin");
    let log = f.temp.path().join("launchctl.log");
    write_executable(
        &bin.join("launchctl"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            log.display()
        ),
    );
    let plist = f
        .user_home
        .join("Library/LaunchAgents/com.flash.watcher.plist");
    fs::create_dir_all(plist.parent().expect("parent")).expect("create dir");
    fs::write(&plist, b"<plist/>").expect("write plist");
    let uninstall = f.flash_tty_with_command("y\n", &["uninstall"], Some(&bin), |_| {});
    assert_success(&uninstall);
    assert!(!plist.exists());
    let calls = fs::read_to_string(&log).expect("read log");
    assert!(calls.contains("unload -w"), "{calls}");
}

#[test]
fn uninstall_purge_keeps_unrelated_files_inside_flash_directories() {
    let f = Fixture::new();
    f.setup_no_service();
    f.enroll();
    let vault = vault_path(&f.flash_home, &f.workspace).expect("vault");
    let foreign_bin = f.flash_home.join("bin/other-tool");
    fs::write(&foreign_bin, b"other").expect("write foreign bin");
    let foreign_project = f.flash_home.join("projects/not-a-vault");
    fs::create_dir_all(&foreign_project).expect("create foreign project");
    fs::write(foreign_project.join("notes.txt"), b"notes").expect("write notes");
    let foreign_record = f.flash_home.join("enrolled/not-a-record.txt");
    fs::write(&foreign_record, b"record").expect("write foreign record");

    assert_success(&f.flash_tty("y\n", &["uninstall", "--purge", "--yes"]));

    assert!(!vault.exists(), "Flash vault must be removed");
    assert!(foreign_bin.is_file(), "unrelated bin file must remain");
    assert!(foreign_project.join("notes.txt").is_file());
    assert!(foreign_record.is_file());
    assert!(f.flash_home.exists());
}

#[test]
fn uninstall_when_not_set_up_is_a_noop() {
    let f = Fixture::new();
    let out = f.flash_tty("y\n", &["uninstall"]);
    assert_success(&out);
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(text.contains("nothing to remove"), "{text}");
    assert!(text.contains("Flash is still installed."), "{text}");
    assert!(!text.contains("uninstalled"), "{text}");
}

#[test]
fn uninstall_purge_without_data_still_requires_a_terminal() {
    let f = Fixture::new();
    f.setup_no_service();
    let refused = f.flash_tty("none", &["uninstall", "--purge"]);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("needs a person at a terminal"),
        "{}",
        stderr(&refused)
    );
    assert!(f.flash_home.join("bin/git").exists());
    let out = f.flash_tty("y\n", &["uninstall", "--purge"]);
    assert_success(&out);
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!text.contains("uninstalled"), "{text}");
    assert!(text.contains("Flash is still installed."), "{text}");
    assert!(!f.flash_home.join("bin/git").exists());
    assert!(!f.trust_dir.join("HOME").exists());
}

#[test]
fn uninstall_system_home_finds_the_pinned_home_without_a_user_registration() {
    let f = Fixture::new();
    let setup = f.flash(&["setup", "--no-service", "--system-home"]);
    assert_success(&setup);
    let other_trust = f.temp.path().join("root-trust");
    fs::create_dir_all(&other_trust).expect("create other trust");
    let un = f.flash_tty_with_command("y\n", &["uninstall", "--system-home"], None, |command| {
        command
            .env_remove("FLASH_HOME")
            .env("FLASH_TRUST_DIR", &other_trust);
    });
    assert_success(&un);
    assert!(!f.system_trust_dir.join("HOME").exists());
    assert!(!f.flash_home.join("bin/git").exists());
}

#[test]
fn uninstall_requires_a_person_at_a_terminal_and_can_be_cancelled() {
    let f = Fixture::new();
    f.setup_no_service();
    f.enroll();

    let refused = f.flash_tty("none", &["uninstall"]);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("needs a person at a terminal"),
        "{}",
        stderr(&refused)
    );
    assert!(f.flash_home.join("bin/git").exists());
    assert!(f.trust_dir.join("HOME").exists());

    let cancelled = f.flash_tty("n\n", &["uninstall"]);
    assert_success(&cancelled);
    let cancelled_text = format!("{}{}", stdout(&cancelled), stderr(&cancelled));
    assert!(cancelled_text.contains("cancelled"), "{cancelled_text}");
    assert!(f.flash_home.join("bin/git").exists());
    assert!(f.trust_dir.join("HOME").exists());

    let done = f.flash_tty("y\n", &["uninstall"]);
    assert_success(&done);
    let done_text = format!("{}{}", stdout(&done), stderr(&done));
    assert!(!done_text.contains("uninstalled"), "{done_text}");
    assert!(
        done_text.contains("Flash is still installed."),
        "{done_text}"
    );
    assert!(!f.flash_home.join("bin/git").exists());
    assert!(!f.trust_dir.join("HOME").exists());
}

#[test]
fn uninstall_purge_yes_still_requires_a_terminal() {
    let f = Fixture::new();
    f.setup_no_service();
    f.enroll();

    let refused = f.flash_tty("none", &["uninstall", "--purge", "--yes"]);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("needs a person at a terminal"),
        "{}",
        stderr(&refused)
    );
    assert!(f.flash_home.join("projects").is_dir());
    assert!(f.trust_dir.join("HOME").exists());

    let done = f.flash_tty("y\n", &["uninstall", "--purge", "--yes"]);
    assert_success(&done);
    let done_text = format!("{}{}", stdout(&done), stderr(&done));
    assert!(!done_text.contains("uninstalled"), "{done_text}");
    assert!(
        done_text.contains("Flash is still installed."),
        "{done_text}"
    );
    assert!(!f.flash_home.exists());
}

const LINKS: [&str; 3] = ["bin/git", "run-bin/rm", "run-bin/mv"];

fn point_links(f: &Fixture, target: &str) {
    for link in LINKS {
        let link = f.flash_home.join(link);
        fs::remove_file(&link).expect("remove link");
        symlink(target, &link).expect("link");
    }
}

#[test]
fn uninstall_after_a_move_needs_no_cleanup() {
    let f = Fixture::new();
    f.setup_no_service();
    point_links(&f, "/old place/flash");

    assert_success(&f.flash_tty("y\n", &["uninstall"]));

    for link in LINKS {
        assert!(!f.flash_home.join(link).is_symlink(), "{link} was left");
    }
}

#[test]
fn uninstall_names_every_foreign_link_at_once_and_one_cleanup_is_enough() {
    let f = Fixture::new();
    f.setup_no_service();
    let target = "/opt/flash-renamed";
    point_links(&f, target);

    let out = f.flash_tty("y\n", &["uninstall"]);

    assert!(!out.status.success());
    let message = stderr(&out);
    for link in LINKS {
        let path = f.flash_home.join(link);
        assert!(
            message.contains(&format!("{} -> {target}", path.display())),
            "{link} is not listed: {message}"
        );
    }
    assert!(
        f.flash_home.join("env.sh").is_file(),
        "something was removed"
    );
    let cleanup = message
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("rm -- "))
        .expect("a cleanup command");
    let status = Command::new("/bin/sh").args(["-c", cleanup]).status();
    assert!(status.expect("run cleanup").success(), "{cleanup}");
    assert_success(&f.flash_tty("y\n", &["uninstall"]));
}

#[test]
fn uninstall_keeps_files_that_are_not_links_out_of_the_removal_command() {
    let f = Fixture::new();
    f.setup_no_service();
    let own = f.flash_home.join("run-bin/mv");
    point_links(&f, "/opt/flash-renamed");
    fs::remove_file(&own).expect("remove link");
    fs::write(&own, "my own script\n").expect("write file");

    let message = stderr(&f.flash_tty("y\n", &["uninstall"]));

    let cleanup = message
        .lines()
        .find(|line| line.trim().starts_with("rm -- "))
        .expect("a cleanup command");
    assert!(!cleanup.contains("run-bin/mv"), "{message}");
    assert!(message.contains("move it aside"), "{message}");
    assert!(message.contains(&own.display().to_string()), "{message}");
    assert!(own.is_file());
}
