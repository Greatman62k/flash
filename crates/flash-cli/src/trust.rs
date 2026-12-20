//! Which Flash home the Git guard and the `rm`/`mv` shims trust.
//!
//! `FLASH_HOME` comes from the environment, so whoever starts a command picks it.
//! If the guard believed it, a directory holding only a `real-git` file would send
//! the checkpoint to a vault that `flash undo` never reads, and an empty `DISABLED`
//! file under the project's vault id would switch protection off with nothing
//! recorded in the real home. The guard also cannot learn its home from how it was
//! called: the wrapper is a symlink and `argv[0]` is usually just `git`.
//!
//! So `flash setup` registers the home in a location environment variables cannot move:
//! a per-user data directory found through the password database, or `/etc/flash`
//! when the runtime uid has no passwd entry. In that system-directory case, root
//! must pin the home during image construction with `--system-home`.
//!
//! - if the directory has a `HOME` file, the home is the absolute path inside it;
//! - otherwise, if it holds a `real-git` file, it is itself the home;
//! - for a normal user with no registration or old setup marker, the old rule
//!   applies: `FLASH_HOME`, then the platform default;
//! - for an unmapped uid, a missing system pin fails closed: `FLASH_HOME` is not
//!   accepted as a substitute for `/etc/flash/HOME`.
//!
//! `flash setup` also leaves a `SETUP` marker there. If the marker (or a setup
//! artifact such as `bin/git`) is present but no home is registered, someone
//! removed the registration, and the old `FLASH_HOME` rule must not quietly
//! resume: the guard and the CLI refuse until `flash setup` is run again, and
//! the daemon raises a notification.
//!
//! Once a home is registered it is the only home the guard uses. A different
//! `FLASH_HOME` is ignored, never followed. This is not a security boundary: the
//! same user can still run `/usr/bin/git` or edit the registered home directly, as
//! the README says. It closes the quiet route, where the guard runs, looks
//! protective, and leaves no trace in the real home.

use std::env;
use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::project;
use crate::setup::DoctorCheckState;

/// File in the trust directory that names a home kept somewhere else.
const POINTER: &str = "HOME";
/// A trust directory holding this file is itself the registered home.
const REAL_GIT: &str = "real-git";
/// Written by `flash setup`; its presence without a registration means the
/// registration was removed.
const SETUP_MARKER: &str = "SETUP";

/// The home to use, and the `FLASH_HOME` it replaced, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedHome {
    pub path: PathBuf,
    /// Set when the environment named a home other than the registered one.
    pub ignored_env: Option<PathBuf>,
}

impl TrustedHome {
    /// Tell the caller that `FLASH_HOME` was not followed. Call this only where
    /// extra stderr is acceptable: a safe Git command must keep Git's exact output.
    ///
    /// The mismatch is also appended to `events.log` in the registered home, so
    /// the daemon can notify the user and a bypass attempt leaves a trace there.
    pub fn announce_ignored(&self) {
        if let Some(requested) = &self.ignored_env {
            eprintln!(
                "flash: ignoring FLASH_HOME={}; protecting with the registered home {}",
                requested.display(),
                self.path.display()
            );
            let cwd = env::current_dir()
                .map_or_else(|_| "?".to_string(), |dir| dir.display().to_string());
            crate::events::record_best_effort(
                &self.path,
                "home-mismatch",
                None,
                &format!("FLASH_HOME={} cwd={cwd}", requested.display()),
            );
        }
    }
}

/// What `flash setup` has to do to register a home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registration {
    /// The home is already the registered one.
    Registered,
    /// The home is not registered yet; write the pointer file.
    WritePointer,
    /// There is no per-user directory to record it in on this machine.
    Unavailable,
}

/// The home the guard and shims must use, from the real environment.
pub fn trusted_home() -> Result<TrustedHome> {
    resolve(trust_dir()?.as_deref(), env::var_os("FLASH_HOME"))
}

/// The home for `flash` commands and the daemon: the registered home, with the
/// same note and event as the guard when `FLASH_HOME` names another one.
/// `flash setup` reads `FLASH_HOME` directly because it decides what gets
/// registered; doctor uses the trusted home and reports a missing pin as an error.
pub fn cli_home() -> Result<PathBuf> {
    let trusted = trusted_home()?;
    trusted.announce_ignored();
    Ok(trusted.path)
}

/// Resolve the home from an explicit trust directory and `FLASH_HOME` value.
pub fn resolve(trust_dir: Option<&Path>, env_home: Option<OsString>) -> Result<TrustedHome> {
    let Some(registered) = registered_home(trust_dir)? else {
        if let Some(dir) = trust_dir.filter(|dir| setup_was_run(dir)) {
            if is_system_trust_dir(dir) {
                bail!(
                    "{}; Flash will not guess a home from FLASH_HOME",
                    missing_registration_message(dir)
                );
            }
            bail!(
                "the Flash home registration in {} is missing, so Flash will not guess a home from FLASH_HOME; ask the user to run `flash setup`",
                dir.display()
            );
        }
        return Ok(TrustedHome {
            path: project::flash_home_from(env_home)?,
            ignored_env: None,
        });
    };
    // An empty variable is an unset one, not a request for another home.
    let ignored_env = env_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|requested| !same_directory(requested, &registered));
    Ok(TrustedHome {
        path: registered,
        ignored_env,
    })
}

/// Check whether `home` can be registered, without changing anything.
pub fn plan_registration(trust_dir: Option<&Path>, home: &Path) -> Result<Registration> {
    let Some(dir) = trust_dir else {
        return Ok(Registration::Unavailable);
    };
    if let Some(current) = registered_home(Some(dir))? {
        if same_directory(&current, home) {
            return Ok(Registration::Registered);
        }
        bail!(
            "this machine's Flash home is {}, not {}; the guard only follows the registered home. \
             To move it, delete {} and run `flash setup` again",
            current.display(),
            home.display(),
            pointer_hint(dir, &current)
        );
    }
    if same_directory(dir, home) {
        // Setup writes `real-git` into the home, which registers it.
        return Ok(Registration::Registered);
    }
    Ok(Registration::WritePointer)
}

/// Record `home` as this user's Flash home. Run after the home is fully set up.
pub fn register_home(trust_dir: Option<&Path>, home: &Path) -> Result<Registration> {
    let plan = plan_registration(trust_dir, home)?;
    if trust_dir.is_some_and(is_system_trust_dir) && plan == Registration::WritePointer {
        bail!(
            "no system Flash home is pinned in {}; run `flash setup --no-service --system-home` as root during image build",
            system_trust_dir().join(POINTER).display()
        );
    }
    if let (Registration::WritePointer, Some(dir)) = (&plan, trust_dir) {
        flash_engine::platform::create_private_dir_all(dir)
            .with_context(|| format!("create {}", dir.display()))?;
        let mut bytes = path_bytes(home);
        bytes.push(b'\n');
        project::write_private_atomic(&dir.join(POINTER), &bytes)?;
    }
    if let Some(dir) = trust_dir
        && !is_system_trust_dir(dir)
        && plan != Registration::Unavailable
    {
        flash_engine::platform::create_private_dir_all(dir)
            .with_context(|| format!("create {}", dir.display()))?;
        project::write_private_atomic(&dir.join(SETUP_MARKER), b"flash setup ran here\n")?;
    }
    Ok(plan)
}

/// Pin the Flash home in a root-owned, world-readable system registration file.
/// This is intended for image builds where the runtime uid has no passwd entry.
pub(crate) fn require_system_home_privilege() -> Result<()> {
    require_root("`flash setup --no-service --system-home` must be run as root")
}

/// Fail unless the process is root. Test builds skip the check so the
/// system-home paths can be exercised without touching `/etc/flash`.
pub(crate) fn require_root(message: &str) -> Result<()> {
    #[cfg(unix)]
    {
        #[cfg(not(feature = "test-seams"))]
        if !nix::unistd::Uid::effective().is_root() {
            bail!("{message}");
        }
        let _ = message;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = message;
        bail!("a system Flash home registration is only supported on Unix");
    }
}

/// Validate the root-controlled system pin before setup changes the selected home.
pub(crate) fn plan_system_home(home: &Path) -> Result<()> {
    require_system_home_privilege()?;
    let dir = system_trust_dir();
    match registered_home(Some(&dir))? {
        Some(current) if same_directory(&current, home) => Ok(()),
        Some(current) => bail!(
            "the system Flash home is {}, not {}; refusing to replace {}",
            current.display(),
            home.display(),
            dir.join(POINTER).display()
        ),
        None => Ok(()),
    }
}

pub fn register_system_home(home: &Path) -> Result<()> {
    require_system_home_privilege()?;
    #[cfg(unix)]
    {
        register_system_home_at(&system_trust_dir(), home)
    }
    #[cfg(not(unix))]
    {
        let _ = home;
        bail!("a system Flash home registration is only supported on Unix");
    }
}

#[cfg(unix)]
fn register_system_home_at(dir: &Path, home: &Path) -> Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    match registered_home(Some(dir))? {
        Some(current) if same_directory(&current, home) => return Ok(()),
        Some(current) => bail!(
            "the system Flash home is {}, not {}; refusing to replace {}",
            current.display(),
            home.display(),
            dir.join(POINTER).display()
        ),
        None => {}
    }

    if !home.is_absolute() {
        bail!("the system Flash home must be an absolute path");
    }
    match fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            bail!("{} must be a real directory, not a symlink", dir.display());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o755))
                .with_context(|| format!("set permissions on {}", dir.display()))?;
        }
        Err(error) => return Err(error).with_context(|| format!("stat {}", dir.display())),
    }

    #[cfg(not(feature = "test-seams"))]
    validate_system_directory(dir)?;

    let pointer = dir.join(POINTER);
    let temp = dir.join(format!(".{POINTER}.{}", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o644);
    let mut file = options
        .open(&temp)
        .with_context(|| format!("create {}", temp.display()))?;
    let mut bytes = path_bytes(home);
    bytes.push(b'\n');
    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&temp);
        return Err(error).with_context(|| format!("write {}", temp.display()));
    }
    drop(file);
    if let Err(error) = fs::rename(&temp, &pointer) {
        let _ = fs::remove_file(&temp);
        return Err(error).with_context(|| format!("replace {}", pointer.display()));
    }
    flash_engine::platform::sync_dir(dir).with_context(|| format!("sync {}", dir.display()))?;
    Ok(())
}

/// Check that removing `home`'s registration would not remove a pointer to a
/// different Flash home. A malformed pointer is removable: it cannot be used.
pub fn check_unregister_home(trust_dir: Option<&Path>, home: &Path) -> Result<()> {
    let Some(dir) = trust_dir else {
        return Ok(());
    };
    check_pointer_removal(dir, home)
}

/// Remove the home registration pointer and setup marker for `home`.
pub fn unregister_home(trust_dir: Option<&Path>, home: &Path) -> Result<Vec<PathBuf>> {
    let Some(dir) = trust_dir else {
        return Ok(Vec::new());
    };
    check_pointer_removal(dir, home)?;
    let mut removed = Vec::new();
    let pointer = dir.join(POINTER);
    match fs::remove_file(&pointer) {
        Ok(()) => removed.push(pointer),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("remove {}", pointer.display()));
        }
    }
    let marker = dir.join(SETUP_MARKER);
    match fs::remove_file(&marker) {
        Ok(()) => removed.push(marker),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("remove {}", marker.display()));
        }
    }
    Ok(removed)
}

/// The Flash home named by the root-controlled system pin, if any.
pub fn registered_system_home() -> Result<Option<PathBuf>> {
    registered_home(Some(&system_trust_dir()))
}

/// Check the root-controlled system pin before removing it.
pub fn check_unregister_system_home(home: &Path) -> Result<()> {
    check_pointer_removal(&system_trust_dir(), home)
}

/// Remove the system home pin in `/etc/flash/HOME` when it names `home`.
pub fn unregister_system_home(home: &Path) -> Result<Vec<PathBuf>> {
    let dir = system_trust_dir();
    check_pointer_removal(&dir, home)?;
    let pointer = dir.join(POINTER);
    match fs::remove_file(&pointer) {
        Ok(()) => Ok(vec![pointer]),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).with_context(|| format!("remove {}", pointer.display())),
    }
}

fn check_pointer_removal(dir: &Path, home: &Path) -> Result<()> {
    let pointer = dir.join(POINTER);
    let metadata = match fs::symlink_metadata(&pointer) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("stat {}", pointer.display())),
    };
    if metadata.file_type().is_dir() {
        bail!(
            "{} is a directory, not a Flash registration pointer",
            pointer.display()
        );
    }
    let bytes = fs::read(&pointer).with_context(|| format!("read {}", pointer.display()))?;
    let current = path_from_bytes(trim_line_ending(&bytes));
    if current.is_absolute() && !same_directory(&current, home) {
        bail!(
            "the Flash home registration in {} points to {}, not {}; refusing to remove it",
            dir.display(),
            current.display(),
            home.display()
        );
    }
    Ok(())
}

/// Explain how an operator can create the required root-controlled pin.
pub fn missing_registration_message(dir: &Path) -> String {
    format!(
        "no system Flash home is pinned in {}; run `flash setup --no-service --system-home` as root during image build",
        dir.join(POINTER).display()
    )
}

/// What `flash doctor` reports about the registration for `flash_home`.
pub fn check_registration(
    trust_dir: Option<&Path>,
    flash_home: &Path,
) -> (DoctorCheckState, Vec<String>) {
    let Some(dir) = trust_dir else {
        return (DoctorCheckState::Skip, Vec::new());
    };
    let problem = match registered_home(Some(dir)) {
        Err(error) => error.to_string(),
        Ok(Some(registered)) if same_directory(&registered, flash_home) => {
            return (DoctorCheckState::Ok, Vec::new());
        }
        Ok(Some(registered)) => format!(
            "the registered Flash home is {} but this shell uses {}; the Git guard follows the registered home and ignores FLASH_HOME. Unset FLASH_HOME or delete {} and run `flash setup`",
            registered.display(),
            flash_home.display(),
            pointer_hint(dir, &registered)
        ),
        Ok(None) if is_system_trust_dir(dir) => missing_registration_message(dir),
        Ok(None) => format!(
            "no Flash home is registered, so the Git guard still follows FLASH_HOME from the environment and a fake home can switch protection off; run `flash setup` to register {}",
            flash_home.display()
        ),
    };
    (DoctorCheckState::Fail, vec![problem])
}

/// Whether `flash setup` has run for this user: its marker, or the files an
/// older setup left in the default home.
fn setup_was_run(dir: &Path) -> bool {
    is_system_trust_dir(dir)
        || dir.join(SETUP_MARKER).is_file()
        || fs::symlink_metadata(dir.join("bin/git")).is_ok()
        || dir.join("env.sh").is_file()
}

/// Whether `flash setup` has run for this user and Flash home.
///
/// Test builds without a trust directory keep the old behaviour (no prompt):
/// the trust directory is how production knows whether setup ran.
pub fn setup_complete(flash_home: &Path) -> bool {
    let Ok(trust_dir) = trust_dir() else {
        return false;
    };
    let Some(dir) = trust_dir else {
        return true;
    };
    if setup_was_run(&dir) {
        return true;
    }
    if let Ok(Some(registered)) = registered_home(Some(&dir))
        && (registered.join("bin/git").exists()
            || registered.join("env.sh").is_file()
            || registered.join(SETUP_MARKER).is_file())
    {
        return true;
    }
    flash_home.join("bin/git").exists()
        || flash_home.join("env.sh").is_file()
        || flash_home.join(SETUP_MARKER).is_file()
}

/// The registered home, if this machine has one.
pub fn registered_home(trust_dir: Option<&Path>) -> Result<Option<PathBuf>> {
    let Some(dir) = trust_dir else {
        return Ok(None);
    };
    if is_system_trust_dir(dir) {
        match fs::symlink_metadata(dir) {
            Ok(_) => {
                #[cfg(all(unix, not(feature = "test-seams")))]
                validate_system_directory(dir)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error).with_context(|| format!("stat {}", dir.display())),
        }
    }
    let pointer = dir.join(POINTER);
    match fs::symlink_metadata(&pointer) {
        Ok(_) => {
            if is_system_trust_dir(dir) {
                #[cfg(all(unix, not(feature = "test-seams")))]
                validate_system_pointer(&pointer)?;
            }
            let bytes =
                fs::read(&pointer).with_context(|| format!("read {}", pointer.display()))?;
            let home = path_from_bytes(trim_line_ending(&bytes));
            if home.as_os_str().is_empty() || !home.is_absolute() {
                bail!(
                    "{} must hold the absolute path of the Flash home; fix or delete it and run `flash setup`",
                    pointer.display()
                );
            }
            return Ok(Some(home));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("stat {}", pointer.display())),
    }
    Ok(dir.join(REAL_GIT).is_file().then(|| dir.to_path_buf()))
}

/// The registration directory for this account: per-user, or `/etc/flash` when
/// the uid has no passwd entry and needs a root-provisioned container pin.
pub fn trust_dir() -> Result<Option<PathBuf>> {
    platform_trust_dir()
}

/// Tests relocate the directory; production never reads the environment here.
#[cfg(feature = "test-seams")]
fn platform_trust_dir() -> Result<Option<PathBuf>> {
    Ok(env::var_os("FLASH_TRUST_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from))
}

/// The platform data directory under the home recorded for this user id.
#[cfg(all(unix, not(feature = "test-seams")))]
fn platform_trust_dir() -> Result<Option<PathBuf>> {
    let uid = nix::unistd::Uid::current();
    match nix::unistd::User::from_uid(uid) {
        Ok(Some(user)) => Ok(Some(trust_dir_for_account(
            Some(&user.dir),
            &system_trust_dir(),
        ))),
        // A bare container uid has no per-user data directory. Use the
        // root-controlled system pointer prepared during the image build.
        Ok(None) => Ok(Some(trust_dir_for_account(None, &system_trust_dir()))),
        Err(error) => bail!("cannot look up the account for user id {uid}: {error}"),
    }
}

#[cfg(all(not(unix), not(feature = "test-seams")))]
fn platform_trust_dir() -> Result<Option<PathBuf>> {
    Ok(None)
}

/// The directory `directories::ProjectDirs` picks for `flash`, from a given home.
#[cfg(all(unix, any(not(feature = "test-seams"), test)))]
fn default_data_dir(user_home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        user_home.join("Library/Application Support/flash")
    } else {
        user_home.join(".local/share/flash")
    }
}

#[cfg(all(unix, any(not(feature = "test-seams"), test)))]
fn trust_dir_for_account(user_home: Option<&Path>, system_dir: &Path) -> PathBuf {
    user_home.map_or_else(|| system_dir.to_path_buf(), default_data_dir)
}

/// System registration directory used only when the uid has no passwd entry.
#[cfg(unix)]
fn system_trust_dir() -> PathBuf {
    #[cfg(feature = "test-seams")]
    if let Some(path) = env::var_os("FLASH_SYSTEM_TRUST_DIR").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    PathBuf::from("/etc/flash")
}

#[cfg(not(unix))]
fn system_trust_dir() -> PathBuf {
    PathBuf::from("/etc/flash")
}

fn is_system_trust_dir(dir: &Path) -> bool {
    dir == system_trust_dir()
}

pub(crate) fn is_system_trust_directory(dir: Option<&Path>) -> bool {
    dir.is_some_and(is_system_trust_dir)
}

#[cfg(all(unix, not(feature = "test-seams")))]
fn validate_system_directory(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata = fs::symlink_metadata(dir).with_context(|| format!("stat {}", dir.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!("{} must be a real directory", dir.display());
    }
    let mode = metadata.permissions().mode();
    if metadata.uid() != 0 || mode & 0o022 != 0 || mode & 0o005 != 0o005 {
        bail!(
            "{} must be root-owned, readable/traversable by runtime users, and not writable by group or others",
            dir.display()
        );
    }
    Ok(())
}

#[cfg(all(unix, not(feature = "test-seams")))]
fn validate_system_pointer(path: &Path) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata =
        fs::symlink_metadata(path).with_context(|| format!("stat {}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!("{} must be a regular file, not a symlink", path.display());
    }
    let mode = metadata.permissions().mode();
    if metadata.uid() != 0 || mode & 0o022 != 0 || mode & 0o004 == 0 {
        bail!(
            "{} must be root-owned, readable by runtime users, and not writable by group or others",
            path.display()
        );
    }
    Ok(())
}

fn pointer_hint(dir: &Path, current: &Path) -> String {
    if current == dir {
        dir.join(REAL_GIT).display().to_string()
    } else {
        dir.join(POINTER).display().to_string()
    }
}

/// Whether two paths are the same directory, looking through symlinks.
pub fn same_directory(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn trim_line_ending(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(test)]
#[path = "trust_tests.rs"]
mod tests;
