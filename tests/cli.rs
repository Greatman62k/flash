use std::process::Command;

fn trail() -> Command {
    Command::new(env!("CARGO_BIN_EXE_trail"))
}

#[test]
fn help_and_version_succeed() {
    let help = trail().arg("--help").output().expect("run trail --help");
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("A flight recorder for your code"));
    assert!(stdout.contains("daemon"));

    let version = trail()
        .arg("--version")
        .output()
        .expect("run trail --version");
    assert!(version.status.success());
    let stdout = String::from_utf8_lossy(&version.stdout);
    assert!(stdout.starts_with("trail "));
}

#[test]
fn daemon_is_an_explicit_stub() {
    let output = trail().arg("daemon").output().expect("run trail daemon");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("daemon is not implemented"));
}

#[cfg(unix)]
#[test]
fn git_argv0_selects_the_shim_stub() {
    use std::os::unix::process::CommandExt;

    let output = trail().arg0("git").output().expect("run as git");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("git shim is not implemented"));
}

#[test]
fn no_args_shows_usage_and_fails() {
    let output = trail().output().expect("run trail");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Usage: trail"));
}
