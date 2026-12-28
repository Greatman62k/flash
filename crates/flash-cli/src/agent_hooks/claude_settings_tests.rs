use super::*;

/// The managed directory and the user's home, both empty.
fn machine() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().expect("temp dir");
    let (managed, home) = (temp.path().join("managed"), temp.path().join("home"));
    fs::create_dir_all(managed.join("managed-settings.d")).expect("managed dir");
    fs::create_dir_all(home.join(".claude")).expect("home dir");
    (temp, managed, home)
}

fn write(path: PathBuf, text: &str) {
    fs::write(path, text).expect("write settings");
}

fn reason(managed: &Path, home: &Path) -> Option<String> {
    match check(managed, home, None).unwrap_or_else(Some) {
        Some(Health::Disabled(reason) | Health::Unreadable(reason)) => Some(reason),
        _ => None,
    }
}

#[test]
fn managed_settings_can_stop_user_hooks() {
    for key in [ALL_OFF, MANAGED_ONLY] {
        let (_temp, managed, home) = machine();
        write(
            managed.join("managed-settings.json"),
            &format!(r#"{{"{key}": true}}"#),
        );

        let told = reason(&managed, &home).expect("reported");

        assert!(told.contains(key), "{told}");
    }
}

#[test]
fn a_managed_value_overrides_the_user() {
    let (_temp, managed, home) = machine();
    write(
        home.join(".claude/settings.json"),
        r#"{"disableAllHooks": true}"#,
    );
    write(
        managed.join("managed-settings.json"),
        r#"{"disableAllHooks": false}"#,
    );

    assert_eq!(reason(&managed, &home), None);
}

#[test]
fn drop_in_files_apply_in_name_order_after_the_base() {
    let (_temp, managed, home) = machine();
    write(
        managed.join("managed-settings.json"),
        r#"{"disableAllHooks": false}"#,
    );
    let drop_ins = managed.join("managed-settings.d");
    write(drop_ins.join("20-off.json"), r#"{"disableAllHooks": true}"#);
    write(drop_ins.join("10-on.json"), r#"{"disableAllHooks": false}"#);
    write(drop_ins.join("notes.txt"), "ignored");

    let told = reason(&managed, &home).expect("reported");

    assert!(told.contains("20-off.json"), "{told}");
}

#[test]
fn unreadable_managed_settings_are_not_taken_as_fine() {
    let (_temp, managed, home) = machine();
    write(managed.join("managed-settings.json"), "{ not json");

    assert!(reason(&managed, &home).is_some());
}
