//! Machine setup and doctor checks.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flash_engine::platform;

pub(crate) mod fish;
pub(crate) mod links;

const MARKER_START: &str = "# >>> flash >>>";
const MARKER_END: &str = "# <<< flash <<<";
const SERVICE_SKIPPED_MARKER: &str = "SERVICE_SKIPPED";

/// Paths used by setup and doctor.
#[derive(Debug, Clone)]
pub struct SetupPaths {
    pub flash_home: PathBuf,
    pub real_git: PathBuf,
    pub current_exe: PathBuf,
    pub shell_files: Vec<PathBuf>,
}

/// Result state of one doctor check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoctorCheckState {
    Ok,
    Warn,
    Fail,
    Skip,
}

impl DoctorCheckState {
    /// Stable name used in JSON output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

/// One doctor check and the problems it found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorCheck {
    pub name: &'static str,
    pub state: DoctorCheckState,
    pub problems: Vec<String>,
}

/// Problems found by doctor, grouped by check.
#[derive(Debug, Default)]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
}

impl DoctorReport {
    pub(crate) fn add(&mut self, name: &'static str, problems: Vec<String>) {
        let state = if problems.is_empty() {
            DoctorCheckState::Ok
        } else {
            DoctorCheckState::Fail
        };
        self.add_state(name, state, problems);
    }

    pub(crate) fn add_state(
        &mut self,
        name: &'static str,
        state: DoctorCheckState,
        problems: Vec<String>,
    ) {
        match state {
            DoctorCheckState::Fail => self.problems.extend(problems.iter().cloned()),
            DoctorCheckState::Warn => self.warnings.extend(problems.iter().cloned()),
            DoctorCheckState::Ok | DoctorCheckState::Skip => {}
        }
        self.checks.push(DoctorCheck {
            name,
            state,
            problems,
        });
    }
}

/// Current user's home directory, preferring `HOME` so tests and custom shells work.
pub fn home_dir() -> Result<PathBuf> {
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return Ok(PathBuf::from(home));
    }
    crate::project::home_dir()
}

/// Shell startup files that should receive the Flash hook.
pub fn shell_files_for(home: &Path) -> Vec<PathBuf> {
    let mut files = vec![
        home.join(".bashrc"),
        home.join(".zshrc"),
        home.join(".zshenv"),
        home.join(".zprofile"),
    ];
    let mut login = Vec::new();
    for name in [".bash_profile", ".bash_login", ".profile"] {
        let path = home.join(name);
        if path.exists() {
            login.push(path);
        }
    }
    if login.is_empty() {
        login.push(home.join(".profile"));
    }
    files.extend(login);
    files.extend(fish::hook_file(home));
    files
}

/// Install the Git wrapper, environment file and shell hooks.
pub fn setup_machine(paths: &SetupPaths) -> Result<()> {
    links::check(paths, &system_bin_dir())?;
    setup_wrapper(paths)?;
    setup_env(paths)?;
    setup_shell_hooks(paths)?;
    setup_run_shims(paths)?;
    if let Some(home) = home_from_shell_files(&paths.shell_files) {
        let _ = crate::agent_hooks::install_all(home, &paths.current_exe)?;
    }
    Ok(())
}

/// The user's home directory, when setup has a shell file there.
pub(crate) fn home_from_shell_files(files: &[PathBuf]) -> Option<&Path> {
    files.first().and_then(|file| file.parent())
}

/// Record an explicit choice not to install a background service.
pub(crate) fn mark_service_skipped(flash_home: &Path) -> Result<()> {
    crate::project::write_private_atomic(
        &flash_home.join(SERVICE_SKIPPED_MARKER),
        b"flash setup --no-service\n",
    )
}

/// Whether setup intentionally left the background service uninstalled.
pub(crate) fn service_was_skipped(flash_home: &Path) -> bool {
    flash_home.join(SERVICE_SKIPPED_MARKER).is_file()
}

/// Whether this executable has its installed Git wrapper in this Flash home.
pub(crate) fn guard_wrapper_is_installed(flash_home: &Path) -> bool {
    wrapper_points_to_current(&flash_home.join("bin/git"))
}

/// Whether `/usr/local/bin/git` (or the test-seam override) points to this
/// executable.
pub(crate) fn system_wrapper_is_installed() -> bool {
    wrapper_points_to_current(&system_bin_dir().join("git"))
}

fn wrapper_points_to_current(wrapper: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(wrapper) else {
        return false;
    };
    if !metadata.file_type().is_symlink() {
        return false;
    }
    let Ok(target) = fs::read_link(wrapper) else {
        return false;
    };
    let target = resolve_link_target(wrapper, target);
    let Ok(current) = std::env::current_exe() else {
        return false;
    };
    is_executable_file(&target) && fs::canonicalize(&target).ok() == fs::canonicalize(current).ok()
}

/// Clear the explicit skip before attempting a normal service installation.
pub(crate) fn clear_service_skipped(flash_home: &Path) -> Result<()> {
    match fs::remove_file(flash_home.join(SERVICE_SKIPPED_MARKER)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| {
            format!(
                "remove {}",
                flash_home.join(SERVICE_SKIPPED_MARKER).display()
            )
        }),
    }
}

fn ensure_layout(paths: &SetupPaths) -> Result<PathBuf> {
    let bin_dir = paths.flash_home.join("bin");
    platform::create_private_dir_all(&paths.flash_home)
        .with_context(|| format!("create {}", paths.flash_home.display()))?;
    platform::create_private_dir_all(&bin_dir)
        .with_context(|| format!("create {}", bin_dir.display()))?;
    Ok(bin_dir)
}

pub(crate) fn setup_wrapper(paths: &SetupPaths) -> Result<()> {
    let bin_dir = ensure_layout(paths)?;
    let real_git_file = paths.flash_home.join("real-git");
    write_private(&real_git_file, &path_bytes(&paths.real_git)?)?;
    install_wrapper(&bin_dir.join("git"), &paths.current_exe)
}

/// Install the `rm` and `mv` shims used only by `flash run`.
pub(crate) fn setup_run_shims(paths: &SetupPaths) -> Result<()> {
    let run_bin = paths.flash_home.join("run-bin");
    platform::create_private_dir_all(&run_bin)
        .with_context(|| format!("create {}", run_bin.display()))?;
    for tool in ["rm", "mv"] {
        install_wrapper(&run_bin.join(tool), &paths.current_exe)?;
    }
    Ok(())
}

pub(crate) fn setup_env(paths: &SetupPaths) -> Result<()> {
    let bin_dir = ensure_layout(paths)?;
    let env_path = paths.flash_home.join("env.sh");
    let user_bin = user_bin(paths);
    let user_bin = user_bin.as_deref();
    write_private(
        &env_path,
        &render_env_file(&paths.flash_home, &bin_dir, user_bin)?,
    )?;
    write_private(
        &env_path.with_extension("fish"),
        &fish::render_env_file(&paths.flash_home, &bin_dir, user_bin)?,
    )
}

/// `~/.local/bin`, when this `flash` is installed there. `install.sh` uses that
/// folder, and not every system puts it on PATH.
pub(crate) fn user_bin(paths: &SetupPaths) -> Option<PathBuf> {
    let dir = home_from_shell_files(&paths.shell_files)?.join(".local/bin");
    let installed = paths.current_exe.parent()?;
    (fs::canonicalize(&dir).ok()? == fs::canonicalize(installed).ok()?).then_some(dir)
}

pub(crate) fn setup_shell_hooks(paths: &SetupPaths) -> Result<()> {
    let env_path = paths.flash_home.join("env.sh");
    for file in &paths.shell_files {
        install_managed_block(file, &hook_block(file, &env_path)?)?;
    }
    Ok(())
}

/// Check setup health.
pub fn doctor_machine(paths: &SetupPaths, path_env: Option<&OsStr>) -> DoctorReport {
    let mut report = DoctorReport::default();
    let wrapper = paths.flash_home.join("bin/git");
    let env_path = paths.flash_home.join("env.sh");

    let mut wrapper_problems = Vec::new();
    let wrapper_target =
        crate::commands::doctor::check_wrapper(paths, &wrapper, &mut wrapper_problems);
    report.add("Git wrapper", wrapper_problems);

    let mut real_git_problems = Vec::new();
    crate::commands::doctor::check_real_git(
        paths,
        &wrapper,
        wrapper_target.as_deref(),
        &mut real_git_problems,
    );
    report.add("Real Git path", real_git_problems);

    let mut env_problems = Vec::new();
    crate::commands::doctor::check_env_file(paths, &env_path, &mut env_problems);
    if paths
        .shell_files
        .iter()
        .any(|file| fish::is_fish_file(file))
    {
        fish::check_env_file(paths, &mut env_problems);
    }
    report.add("Shell environment file", env_problems);

    if paths.shell_files.is_empty() {
        report.add_state(
            "Shell hooks",
            DoctorCheckState::Skip,
            vec!["per-user startup files are unavailable for this runtime uid; configure PATH and BASH_ENV in the container image".to_string()],
        );
    } else {
        let mut hook_problems = Vec::new();
        crate::commands::doctor::check_shell_hooks(
            &paths.shell_files,
            &env_path,
            &mut hook_problems,
        );
        report.add("Shell hooks", hook_problems);
    }

    let mut path_problems = Vec::new();
    crate::commands::doctor::check_effective_git(
        path_env,
        &wrapper,
        wrapper_target.as_deref(),
        &mut path_problems,
    );
    report.add("Git on PATH", path_problems);

    if let Some(home) = home_from_shell_files(&paths.shell_files)
        && !crate::agent_hooks::detect(home).is_empty()
    {
        report.add(
            "Agent hooks",
            crate::agent_hooks::doctor_problems(home, &paths.current_exe),
        );
    }

    let mut disk_problems = Vec::new();
    match crate::project::available_bytes(&paths.flash_home) {
        Ok(bytes) if bytes < crate::project::FREE_SPACE_FLOOR => disk_problems.push(format!(
            "only {} MiB free; Flash needs at least 2 GiB",
            bytes / (1024 * 1024)
        )),
        Ok(_) => {}
        Err(error) => disk_problems.push(format!("cannot check free space: {error}")),
    }
    report.add("Free disk space", disk_problems);
    report
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    crate::project::write_private_atomic(path, bytes)
}

pub(crate) fn render_env_file(
    flash_home: &Path,
    bin_dir: &Path,
    user_bin: Option<&Path>,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(b"export FLASH_HOME=");
    out.extend_from_slice(&shell_quote(flash_home)?);
    out.push(b'\n');
    out.extend_from_slice(b"_flash_bin=");
    out.extend_from_slice(&shell_quote(bin_dir)?);
    out.push(b'\n');
    out.extend_from_slice(b"case \"${PATH:-}\" in\n");
    out.extend_from_slice(b"  \"${_flash_bin}\"|\"${_flash_bin}:\"*) ;;\n");
    out.extend_from_slice(b"  *) export PATH=\"${_flash_bin}${PATH:+:${PATH}}\" ;;\n");
    out.extend_from_slice(b"esac\n");
    out.extend_from_slice(b"unset _flash_bin\n");
    // Added at the end, so that it shadows nothing.
    if let Some(user_bin) = user_bin {
        out.extend_from_slice(b"_flash_user_bin=");
        out.extend_from_slice(&shell_quote(user_bin)?);
        out.extend_from_slice(b"\ncase \":${PATH:-}:\" in\n");
        out.extend_from_slice(b"  *\":${_flash_user_bin}:\"*) ;;\n");
        out.extend_from_slice(b"  *) export PATH=\"${PATH:+${PATH}:}${_flash_user_bin}\" ;;\n");
        out.extend_from_slice(b"esac\nunset _flash_user_bin\n");
    }
    Ok(out)
}

pub(crate) fn managed_block(env_path: &Path) -> Result<Vec<u8>> {
    let quoted = shell_quote(env_path)?;
    // A leftover hook must stay quiet once `env.sh` is gone: in an `sh` login
    // shell, `.` on a missing file exits before the command runs.
    let load = [b"test -f ".as_slice(), &quoted, b" && . ", &quoted].concat();
    Ok(sh_block(&load, &quoted))
}

fn sh_block(load: &[u8], quoted_env: &[u8]) -> Vec<u8> {
    [
        MARKER_START.as_bytes(),
        b"\n",
        load,
        b"\nexport BASH_ENV=",
        quoted_env,
        b"\n",
        MARKER_END.as_bytes(),
    ]
    .concat()
}

/// The managed block in the syntax of the shell that reads `file`.
pub(crate) fn hook_block(file: &Path, env_path: &Path) -> Result<Vec<u8>> {
    if fish::is_fish_file(file) {
        fish::managed_block(env_path)
    } else {
        managed_block(env_path)
    }
}

/// The block earlier versions wrote for `file`, without the existence check.
/// It still works while the env file exists, so it is not a removed hook.
pub(crate) fn earlier_hook_block(file: &Path, env_path: &Path) -> Result<Vec<u8>> {
    if fish::is_fish_file(file) {
        fish::earlier_managed_block(env_path)
    } else {
        let quoted = shell_quote(env_path)?;
        Ok(sh_block(&[b". ".as_slice(), &quoted].concat(), &quoted))
    }
}

fn install_managed_block(file: &Path, block: &[u8]) -> Result<()> {
    let existing = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error).with_context(|| format!("read {}", file.display())),
    };
    let updated = replace_or_append(&existing, block)
        .with_context(|| format!("update Flash hook in {}", file.display()))?;
    if updated != existing {
        crate::user_file::write(file, &updated)?;
    }
    Ok(())
}

fn replace_or_append(existing: &[u8], block: &[u8]) -> Result<Vec<u8>> {
    // Replace an existing managed block without decoding the user's shell file:
    // dotfiles are byte sequences and may contain non-UTF-8 bytes.
    let mut without_old = match find_block(existing)? {
        Some((start, marker_end)) => {
            let mut end = marker_end;
            if existing[end..].starts_with(b"\r\n") {
                end += 2;
            } else if existing[end..].starts_with(b"\n") {
                end += 1;
            }
            let mut bytes = Vec::with_capacity(existing.len().saturating_sub(end - start));
            bytes.extend_from_slice(&existing[..start]);
            bytes.extend_from_slice(&existing[end..]);
            bytes
        }
        None => existing.to_vec(),
    };
    let block = trim_ascii_end(block);

    if let Some(position) = bash_non_interactive_guard_start(&without_old) {
        let mut updated = Vec::with_capacity(without_old.len() + block.len() + 2);
        updated.extend_from_slice(&without_old[..position]);
        if !updated.is_empty() && !updated.ends_with(b"\n") {
            updated.push(b'\n');
        }
        updated.extend_from_slice(block);
        updated.push(b'\n');
        updated.extend_from_slice(&without_old[position..]);
        return Ok(updated);
    }

    // Add only the line terminator required to keep the managed block on its
    // own line. A second separator newline cannot be distinguished from the
    // user's original trailing blank line when uninstall removes this block.
    if !without_old.is_empty() && !without_old.ends_with(b"\n") {
        without_old.push(b'\n');
    }
    without_old.extend_from_slice(block);
    without_old.push(b'\n');
    Ok(without_old)
}

/// Find Flash's managed block in a shell file.
pub(crate) fn find_block(bytes: &[u8]) -> Result<Option<(usize, usize)>> {
    let starts = find_all(bytes, MARKER_START.as_bytes());
    let ends = find_all(bytes, MARKER_END.as_bytes());
    match (starts.as_slice(), ends.as_slice()) {
        ([], []) => Ok(None),
        ([start], [end]) if end >= start => Ok(Some((*start, end + MARKER_END.len()))),
        _ => bail!("managed Flash block is malformed; remove the block manually"),
    }
}

/// Return the byte offset of the common stock Bash non-interactive return block.
fn bash_non_interactive_guard_start(existing: &[u8]) -> Option<usize> {
    let mut offset = 0;
    for line in existing.split_inclusive(|byte| *byte == b'\n') {
        let trimmed = trim_ascii(line);
        if is_single_line_interactive_guard(trimmed) {
            return Some(offset);
        }
        if trimmed.starts_with(b"case") && contains_bytes(trimmed, b"$-") {
            let remaining = &existing[offset..];
            if let Some(end) = find_subslice(remaining, b"esac") {
                let block = &remaining[..end + b"esac".len()];
                if contains_bytes(block, b"*i*") && contains_bytes(block, b"return") {
                    return Some(offset);
                }
            }
        }
        offset += line.len();
    }
    None
}

/// `[[ $- != *i* ]] && return` (Arch) and `[ -z "$PS1" ] && return` (older Debian).
fn is_single_line_interactive_guard(line: &[u8]) -> bool {
    if !line.starts_with(b"[") || !contains_bytes(line, b"&& return") {
        return false;
    }
    (contains_bytes(line, b"$-") && contains_bytes(line, b"*i*"))
        || contains_bytes(line, b"-z \"$PS1\"")
}

fn trim_ascii(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map_or(start, |index| index + 1);
    &bytes[start..end]
}

fn trim_ascii_end(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map_or(0, |index| index + 1);
    &bytes[..end]
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    find_subslice(haystack, needle).is_some()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn find_all(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() {
        return Vec::new();
    }
    haystack
        .windows(needle.len())
        .enumerate()
        .filter_map(|(index, window)| (window == needle).then_some(index))
        .collect()
}

/// Directory used by the opt-in system-wide Git wrapper.
pub fn system_bin_dir() -> PathBuf {
    #[cfg(feature = "test-seams")]
    if let Some(dir) = std::env::var_os("FLASH_SYSTEM_BIN_DIR").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    PathBuf::from("/usr/local/bin")
}

/// Install a system-wide Git wrapper symlink in `system_bin_dir`.
pub fn install_system_wrapper(system_bin_dir: &Path, current_exe: &Path) -> Result<PathBuf> {
    if !system_bin_dir.is_dir() {
        bail!(
            "system wrapper directory {} does not exist",
            system_bin_dir.display()
        );
    }
    let current_exe = fs::canonicalize(current_exe)
        .with_context(|| format!("canonicalize Flash binary {}", current_exe.display()))?;
    let wrapper = system_bin_dir.join("git");
    match fs::symlink_metadata(&wrapper) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let target = fs::read_link(&wrapper)
                .with_context(|| format!("read system wrapper {}", wrapper.display()))?;
            let resolved = resolve_link_target(&wrapper, target);
            if fs::canonicalize(&resolved).ok().as_ref() == Some(&current_exe) {
                return Ok(wrapper);
            }
            bail!(
                "system wrapper {} points to {}; move it aside before running `flash setup --system`",
                wrapper.display(),
                resolved.display()
            );
        }
        Ok(_) => bail!(
            "{} already exists and is not a Flash wrapper; move it aside before running `flash setup --system`",
            wrapper.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("stat {}", wrapper.display()));
        }
    }

    #[cfg(unix)]
    {
        match std::os::unix::fs::symlink(&current_exe, &wrapper) {
            Ok(()) => Ok(wrapper),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => bail!(
                "cannot write {}: {error}; run `sudo {} setup --system`",
                wrapper.display(),
                current_exe.display()
            ),
            Err(error) => {
                Err(error).with_context(|| format!("create system wrapper {}", wrapper.display()))
            }
        }
    }
    #[cfg(not(unix))]
    {
        bail!("system Git wrapper installation is not supported on this platform");
    }
}

fn install_wrapper(wrapper: &Path, current_exe: &Path) -> Result<()> {
    match fs::symlink_metadata(wrapper) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let target = fs::read_link(wrapper)
                .with_context(|| format!("read wrapper {}", wrapper.display()))?;
            if target == current_exe {
                return Ok(());
            }
            bail!(
                "wrapper {} points to {}; move it aside before running `flash setup`",
                wrapper.display(),
                target.display()
            );
        }
        Ok(_) => bail!(
            "{} already exists and is not a Flash wrapper; move it aside before running `flash setup`",
            wrapper.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("stat {}", wrapper.display())),
    }

    #[cfg(unix)]
    std::os::unix::fs::symlink(current_exe, wrapper)
        .with_context(|| format!("create wrapper {}", wrapper.display()))?;
    #[cfg(not(unix))]
    bail!("Git wrapper installation is not supported on this platform");
    Ok(())
}

pub(crate) fn resolve_link_target(link: &Path, target: PathBuf) -> PathBuf {
    if target.is_absolute() {
        target
    } else {
        link.parent().unwrap_or(Path::new(".")).join(target)
    }
}

pub(crate) fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub(crate) fn shell_quote_path(path: &Path) -> Result<String> {
    let bytes = shell_quote(path)?;
    String::from_utf8(bytes).context("path is not valid UTF-8")
}

fn shell_quote(path: &Path) -> Result<Vec<u8>> {
    let bytes = path_bytes(path)?;
    if bytes.contains(&0) {
        bail!("path {} contains a NUL byte", path.display());
    }
    let mut out = Vec::with_capacity(bytes.len() + 2);
    out.push(b'\'');
    for byte in bytes {
        if byte == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(byte);
        }
    }
    out.push(b'\'');
    Ok(out)
}

pub(crate) fn trim_newline(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Result<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    Ok(path.as_os_str().as_bytes().to_vec())
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Result<Vec<u8>> {
    path.to_str()
        .map(|text| text.as_bytes().to_vec())
        .context("path is not valid UTF-8")
}

#[cfg(unix)]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    String::from_utf8(bytes.to_vec())
        .map(PathBuf::from)
        .map_err(|_| anyhow::anyhow!("path is not valid UTF-8"))
}

#[cfg(test)]
mod bashrc_hook_tests {
    use super::replace_or_append;

    const STOCK_BASHRC: &str = "# ~/.bashrc\n# If not running interactively, don't do anything\ncase $- in\n    *i*) ;;\n      *) return;;\nesac\n\n# User aliases follow\n";
    const FLASH_BLOCK: &str = "# >>> flash >>>\nexport PATH=\"/flash/bin:$PATH\"\n# <<< flash <<<";

    #[test]
    fn installs_flash_block_before_stock_non_interactive_return() {
        let updated = String::from_utf8(
            replace_or_append(STOCK_BASHRC.as_bytes(), FLASH_BLOCK.as_bytes())
                .expect("update block"),
        )
        .expect("UTF-8 test fixture");
        let block = updated.find("# >>> flash >>>").expect("Flash block");
        let early_return = updated.find("case $- in").expect("stock guard");
        assert!(
            block < early_return,
            "Flash block must execute before the early return"
        );
        assert_eq!(updated.matches("# >>> flash >>>").count(), 1);
    }

    #[test]
    fn moves_an_existing_late_flash_block_before_the_early_return() {
        let existing = format!("{STOCK_BASHRC}\n{FLASH_BLOCK}\n");
        let updated = String::from_utf8(
            replace_or_append(existing.as_bytes(), FLASH_BLOCK.as_bytes()).expect("update block"),
        )
        .expect("UTF-8 test fixture");
        let block = updated.find("# >>> flash >>>").expect("Flash block");
        let early_return = updated.find("case $- in").expect("stock guard");
        assert!(block < early_return, "reinstall must migrate the old block");
        assert_eq!(updated.matches("# >>> flash >>>").count(), 1);
    }

    #[test]
    fn installs_before_single_line_early_returns() {
        for guard in ["[[ $- != *i* ]] && return", "[ -z \"$PS1\" ] && return"] {
            let existing = format!("# ~/.bashrc\n{guard}\nalias ll='ls -l'\n");
            let updated = String::from_utf8(
                replace_or_append(existing.as_bytes(), FLASH_BLOCK.as_bytes()).expect("update"),
            )
            .expect("UTF-8 test fixture");
            let block = updated.find("# >>> flash >>>").expect("Flash block");
            assert!(block < updated.find(guard).expect("guard"), "{guard}");
            assert_eq!(updated.matches("# >>> flash >>>").count(), 1);
        }
    }

    #[test]
    fn a_commented_guard_is_not_mistaken_for_one() {
        let existing = "# [[ $- != *i* ]] && return\nalias a=b\n";
        let updated = String::from_utf8(
            replace_or_append(existing.as_bytes(), FLASH_BLOCK.as_bytes()).expect("update"),
        )
        .expect("UTF-8 test fixture");
        assert!(updated.starts_with("# [[ $-"), "{updated}");
    }

    #[test]
    fn install_is_idempotent_before_the_stock_guard() {
        let once = replace_or_append(STOCK_BASHRC.as_bytes(), FLASH_BLOCK.as_bytes())
            .expect("first install");
        let twice = replace_or_append(&once, FLASH_BLOCK.as_bytes()).expect("second install");
        assert_eq!(once, twice);
    }
}
