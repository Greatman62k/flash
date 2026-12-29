//! What to say when a command finds no vault for the project.

use std::fs;
use std::path::Path;

const SHELL_FILES: &[&str] = &[
    ".bashrc",
    ".bash_profile",
    ".profile",
    ".zshrc",
    ".zshenv",
    ".zprofile",
];

pub(super) fn message(home: &Path, workspace: &Path) -> String {
    let user_home = std::env::var_os("HOME");
    if user_home.is_some_and(|user| data_was_removed(home, Path::new(&user))) {
        return format!(
            "Flash was set up with its data in {}, but that data is gone, so the saved history for {} cannot be restored from there; run `flash setup`, then `flash on`",
            home.display(),
            workspace.display()
        );
    }
    format!(
        "project {} is not protected; run `flash on` there",
        workspace.display()
    )
}

/// A shell file still sources `env.sh` from `home`, but the file is not there.
/// `flash uninstall` removes those lines, so it does not look like this.
fn data_was_removed(home: &Path, user_home: &Path) -> bool {
    let env_file = home.join("env.sh");
    if env_file.exists() {
        return false;
    }
    let needle = env_file.to_string_lossy();
    SHELL_FILES.iter().any(|name| {
        fs::read_to_string(user_home.join(name)).is_ok_and(|text| text.contains(needle.as_ref()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn removed_data_is_told_apart_from_a_project_never_protected() {
        let user = tempdir().expect("temp dir");
        let home = user.path().join(".local/share/flash");
        assert!(!data_was_removed(&home, user.path()), "never set up");

        let line = format!(". '{}'\n", home.join("env.sh").display());
        fs::write(user.path().join(".bashrc"), line).expect("rc");
        assert!(data_was_removed(&home, user.path()), "set up, data gone");

        fs::create_dir_all(&home).expect("home");
        fs::write(home.join("env.sh"), "").expect("env");
        assert!(!data_was_removed(&home, user.path()), "data present");
    }
}
