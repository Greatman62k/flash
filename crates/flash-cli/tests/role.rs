#![forbid(unsafe_code)]

use std::ffi::OsStr;

use flash_cli::{Role, role_from_argv0};

#[test]
fn recognizes_git_by_file_stem() {
    assert_eq!(role_from_argv0(OsStr::new("git")), Role::Guard);
    assert_eq!(role_from_argv0(OsStr::new("/usr/bin/git")), Role::Guard);
    assert_eq!(role_from_argv0(OsStr::new("flash")), Role::Cli);
    assert_eq!(role_from_argv0(OsStr::new("/usr/bin/flash")), Role::Cli);
    assert_eq!(role_from_argv0(OsStr::new("rm")), Role::ShellShim);
    assert_eq!(role_from_argv0(OsStr::new("/run-bin/rm")), Role::ShellShim);
    assert_eq!(role_from_argv0(OsStr::new("mv")), Role::ShellShim);
}

#[cfg(unix)]
#[test]
fn non_utf8_argv0_is_not_assumed_to_be_git() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let argv0 = OsString::from_vec(vec![b'g', 0x80, b't']);
    assert_eq!(role_from_argv0(&argv0), Role::Cli);
}
