use super::*;
use tempfile::tempdir;

fn write(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).expect("write file");
}

#[test]
fn nothing_registered_keeps_the_environment_rule() {
    let temp = tempdir().expect("temp dir");
    let trust = temp.path().join("trust");
    fs::create_dir_all(&trust).expect("create trust dir");
    let resolved = resolve(Some(&trust), Some(OsString::from("/elsewhere/home"))).expect("ok");
    assert_eq!(resolved.path, PathBuf::from("/elsewhere/home"));
    assert_eq!(resolved.ignored_env, None);
    assert!(resolve(Some(&trust), Some(OsString::from("relative"))).is_err());
    assert!(resolve(None, Some(OsString::from(""))).is_err());
}

#[test]
fn a_trust_directory_with_real_git_is_the_registered_home() {
    let temp = tempdir().expect("temp dir");
    let trust = temp.path().join("trust");
    fs::create_dir_all(&trust).expect("create trust dir");
    write(&trust.join("real-git"), b"/usr/bin/git");
    let resolved = resolve(Some(&trust), Some(OsString::from("/fake"))).expect("ok");
    assert_eq!(resolved.path, trust);
    assert_eq!(resolved.ignored_env, Some(PathBuf::from("/fake")));
    let same = resolve(Some(&trust), Some(trust.clone().into_os_string())).expect("ok");
    assert_eq!(same.ignored_env, None);
    let unset = resolve(Some(&trust), None).expect("ok");
    assert_eq!((unset.path, unset.ignored_env), (trust, None));
}

#[test]
fn the_pointer_file_wins_over_the_trust_directory() {
    let temp = tempdir().expect("temp dir");
    let trust = temp.path().join("trust");
    let custom = temp.path().join("custom");
    fs::create_dir_all(&trust).expect("create trust dir");
    fs::create_dir_all(&custom).expect("create custom home");
    write(&trust.join("real-git"), b"/usr/bin/git");
    let mut pointer = path_bytes(&custom);
    pointer.extend_from_slice(b"\r\n");
    write(&trust.join("HOME"), &pointer);
    assert_eq!(registered_home(Some(&trust)).expect("ok"), Some(custom));
}

#[test]
fn a_bad_pointer_file_is_an_error_not_a_fallback() {
    let temp = tempdir().expect("temp dir");
    for contents in [&b""[..], b"\n", b"relative/home\n"] {
        write(&temp.path().join("HOME"), contents);
        assert!(registered_home(Some(temp.path())).is_err(), "{contents:?}");
        assert!(resolve(Some(temp.path()), Some(OsString::from("/ok"))).is_err());
    }
}

#[test]
fn an_alias_of_the_registered_home_is_not_a_mismatch() {
    let temp = tempdir().expect("temp dir");
    let trust = fs::canonicalize(temp.path()).expect("canonical").join("t");
    fs::create_dir_all(&trust).expect("create trust dir");
    write(&trust.join("real-git"), b"/usr/bin/git");
    let alias = temp.path().join("alias");
    std::os::unix::fs::symlink(&trust, &alias).expect("symlink");
    let resolved = resolve(Some(&trust), Some(alias.into_os_string())).expect("ok");
    assert_eq!(resolved.ignored_env, None);
}

#[test]
fn registering_a_default_home_writes_no_pointer() {
    let temp = tempdir().expect("temp dir");
    let trust = temp.path().join("flash");
    fs::create_dir_all(&trust).expect("create trust dir");
    assert_eq!(
        register_home(Some(&trust), &trust).expect("register"),
        Registration::Registered
    );
    assert!(!trust.join("HOME").exists());
}

#[test]
fn registering_a_custom_home_writes_a_pointer_that_resolves_back() {
    let temp = tempdir().expect("temp dir");
    let trust = temp.path().join("user/flash");
    let custom = temp.path().join("custom");
    fs::create_dir_all(&custom).expect("create custom home");
    assert_eq!(
        plan_registration(Some(&trust), &custom).expect("plan"),
        Registration::WritePointer
    );
    assert!(!trust.exists(), "planning must not change anything");
    assert_eq!(
        register_home(Some(&trust), &custom).expect("register"),
        Registration::WritePointer
    );
    assert_eq!(
        registered_home(Some(&trust)).expect("ok"),
        Some(custom.clone())
    );
    assert_eq!(
        register_home(Some(&trust), &custom).expect("again"),
        Registration::Registered
    );
}

#[test]
fn a_second_home_is_refused_and_leaves_the_registration_alone() {
    let temp = tempdir().expect("temp dir");
    let trust = temp.path().join("flash");
    let custom = temp.path().join("custom");
    fs::create_dir_all(&trust).expect("create trust dir");
    fs::create_dir_all(&custom).expect("create custom home");
    write(&trust.join("real-git"), b"/usr/bin/git");
    let error = register_home(Some(&trust), &custom).expect_err("conflict");
    let text = error.to_string();
    assert!(text.contains(&trust.display().to_string()), "{text}");
    assert!(text.contains("real-git"), "{text}");
    assert!(!trust.join("HOME").exists());
    assert_eq!(registered_home(Some(&trust)).expect("ok"), Some(trust));
}

#[test]
fn doctor_reports_each_registration_state() {
    let temp = tempdir().expect("temp dir");
    let trust = temp.path().join("flash");
    let other = temp.path().join("other");
    fs::create_dir_all(&trust).expect("create trust dir");
    fs::create_dir_all(&other).expect("create other home");

    let (state, problems) = check_registration(None, &trust);
    assert_eq!((state, problems.len()), (DoctorCheckState::Skip, 0));

    let (state, problems) = check_registration(Some(&trust), &trust);
    assert_eq!(state, DoctorCheckState::Fail);
    assert!(
        problems[0].contains("no Flash home is registered"),
        "{problems:?}"
    );

    write(&trust.join("real-git"), b"/usr/bin/git");
    let (state, problems) = check_registration(Some(&trust), &trust);
    assert_eq!((state, problems.len()), (DoctorCheckState::Ok, 0));

    let (state, problems) = check_registration(Some(&trust), &other);
    assert_eq!(state, DoctorCheckState::Fail);
    assert!(problems[0].contains("ignores FLASH_HOME"), "{problems:?}");

    write(&trust.join("HOME"), b"relative\n");
    let (state, _) = check_registration(Some(&trust), &trust);
    assert_eq!(state, DoctorCheckState::Fail);
}

#[test]
fn no_trust_directory_means_nothing_to_register() {
    assert_eq!(
        register_home(None, Path::new("/some/home")).expect("ok"),
        Registration::Unavailable
    );
}

#[test]
fn the_default_trust_directory_matches_the_platform_data_directory() {
    let dirs = directories::BaseDirs::new().expect("base dirs");
    let expected = directories::ProjectDirs::from("", "", "flash").expect("project dirs");
    // Both derive from HOME here; with XDG_DATA_HOME set the two may differ by design.
    if std::env::var_os("XDG_DATA_HOME").is_none() {
        assert_eq!(default_data_dir(dirs.home_dir()), expected.data_dir());
    }
}

#[test]
fn registering_leaves_the_setup_marker_and_removing_the_registration_then_fails_closed() {
    let temp = tempfile::tempdir().expect("temp dir");
    let dir = temp.path().join("trust");
    let home = temp.path().join("custom-home");
    fs::create_dir_all(&home).expect("home");
    register_home(Some(&dir), &home).expect("register");
    assert!(dir.join("SETUP").is_file());
    assert_eq!(resolve(Some(&dir), None).expect("resolve").path, home);

    fs::remove_file(dir.join("HOME")).expect("remove pointer");
    let error = resolve(Some(&dir), Some(OsString::from("/tmp/fake"))).expect_err("must fail");
    assert!(error.to_string().contains("registration"), "{error}");
    // `flash setup` can still put it back.
    assert_eq!(
        plan_registration(Some(&dir), &home).expect("plan"),
        Registration::WritePointer
    );
}

#[test]
fn an_empty_flash_home_is_not_reported_as_ignored() {
    let temp = tempfile::tempdir().expect("temp dir");
    let dir = temp.path().join("trust");
    fs::create_dir_all(&dir).expect("trust dir");
    fs::write(dir.join("real-git"), b"/usr/bin/git").expect("registered");
    let trusted = resolve(Some(&dir), Some(OsString::new())).expect("resolve");
    assert_eq!(trusted.ignored_env, None);
}

#[test]
fn old_setup_files_without_a_registration_also_fail_closed() {
    let temp = tempfile::tempdir().expect("temp dir");
    let dir = temp.path().join("trust");
    fs::create_dir_all(dir.join("bin")).expect("bin");
    fs::write(dir.join("bin/git"), b"").expect("wrapper");
    assert!(resolve(Some(&dir), None).is_err());
}

#[cfg(unix)]
#[test]
fn an_unmapped_uid_uses_the_system_registration_directory() {
    let temp = tempdir().expect("temp dir");
    let system_dir = temp.path().join("etc/flash");
    assert_eq!(
        trust_dir_for_account(None, &system_dir),
        system_dir,
        "a uid with no passwd entry must use the pinned system home"
    );
    let account_home = temp.path().join("runtime-home");
    assert_eq!(
        trust_dir_for_account(Some(&account_home), &system_dir),
        default_data_dir(&account_home),
        "ordinary accounts must keep their per-user registration"
    );
}

#[cfg(unix)]
#[test]
fn the_system_home_pin_is_readable_and_cannot_be_silently_replaced() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempdir().expect("temp dir");
    let dir = temp.path().join("etc/flash");
    let home = temp.path().join("flash-home");
    let other = temp.path().join("other-home");
    fs::create_dir_all(&home).expect("home");
    fs::create_dir_all(&other).expect("other home");

    register_system_home_at(&dir, &home).expect("pin system home");
    assert_eq!(
        registered_home(Some(&dir)).expect("read pin"),
        Some(home.clone())
    );
    let mode = fs::metadata(dir.join("HOME"))
        .expect("pointer metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o644, "runtime uids must be able to read the pin");

    let error = register_system_home_at(&dir, &other).expect_err("refuse to replace pin");
    assert!(error.to_string().contains("refusing to replace"), "{error}");
    assert_eq!(registered_home(Some(&dir)).expect("read pin"), Some(home));
}
