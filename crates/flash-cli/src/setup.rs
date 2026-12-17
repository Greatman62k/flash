//! Machine setup and doctor checks.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flash_engine::platform;

const MARKER_START: &str = "# >>> flash >>>";
const MARKER_END: &str = "# <<< flash <<<";

/// Paths used by setup and doctor.
#[derive(Debug, Clone)]
pub struct SetupPaths {
    pub flash_home: PathBuf,
    pub real_git: PathBuf,
    pub current_exe: PathBuf,
    pub shell_files: Vec<PathBuf>,
}

/// Problems found by doctor.
#[derive(Debug, Default)]
pub struct DoctorReport {
    pub problems: Vec<String>,
}

/// Install the Git wrapper and shell hooks.
pub fn setup_machine(paths: &SetupPaths) -> Result<()> {
    let bin_dir = paths.flash_home.join("bin");
    platform::create_private_dir_all(&paths.flash_home)
        .with_context(|| format!("create {}", paths.flash_home.display()))?;
    platform::create_private_dir_all(&bin_dir)
        .with_context(|| format!("create {}", bin_dir.display()))?;

    let real_git_file = paths.flash_home.join("real-git");
    fs::write(&real_git_file, path_bytes(&paths.real_git))
        .with_context(|| format!("write {}", real_git_file.display()))?;
    platform::set_private_file(&real_git_file)
        .with_context(|| format!("secure {}", real_git_file.display()))?;

    install_wrapper(&bin_dir.join("git"), &paths.current_exe)?;

    let env_path = paths.flash_home.join("env.sh");
    let env_contents = format!("export PATH={}:\"$PATH\"\n", shell_quote(&bin_dir));
    fs::write(&env_path, env_contents).with_context(|| format!("write {}", env_path.display()))?;
    platform::set_private_file(&env_path)
        .with_context(|| format!("secure {}", env_path.display()))?;

    let block = format!(
        "{MARKER_START}\n. {}\nexport BASH_ENV={}\n{MARKER_END}\n",
        shell_quote(&env_path),
        shell_quote(&env_path)
    );
    for file in &paths.shell_files {
        append_block(file, &block)?;
    }
    Ok(())
}

/// Check setup health.
pub fn doctor_machine(paths: &SetupPaths, path_env: Option<&OsStr>) -> DoctorReport {
    let mut problems = Vec::new();
    let real_git_file = paths.flash_home.join("real-git");
    if !real_git_file.is_file() {
        problems.push(format!(
            "real Git path is missing at {}; run `flash setup`",
            real_git_file.display()
        ));
    }
    let wrapper = paths.flash_home.join("bin/git");
    if fs::read_link(&wrapper).is_err() {
        problems.push(format!(
            "Git wrapper is missing at {}; run `flash setup`",
            wrapper.display()
        ));
    }
    let env_path = paths.flash_home.join("env.sh");
    if !env_path.is_file() {
        problems.push(format!(
            "shell environment file is missing at {}; run `flash setup`",
            env_path.display()
        ));
    }
    if let Some(path_env) = path_env {
        let bin_dir = paths.flash_home.join("bin");
        if !std::env::split_paths(path_env).any(|entry| entry == bin_dir) {
            problems.push(format!(
                "wrapper directory {} is not on PATH; open a new shell or run `flash setup`",
                bin_dir.display()
            ));
        }
    }
    for file in &paths.shell_files {
        match fs::read_to_string(file) {
            Ok(contents) if contents.contains(MARKER_START) => {}
            _ => problems.push(format!(
                "shell file {} is missing the Flash PATH hook; run `flash setup`",
                file.display()
            )),
        }
    }
    match crate::project::available_bytes(&paths.flash_home) {
        Ok(bytes) if bytes < crate::project::FREE_SPACE_FLOOR => problems.push(format!(
            "only {} MiB free; Flash needs at least 2 GiB",
            bytes / (1024 * 1024)
        )),
        Ok(_) => {}
        Err(error) => problems.push(format!("cannot check free space: {error}")),
    }
    DoctorReport { problems }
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

fn append_block(file: &Path, block: &str) -> Result<()> {
    let existing = match fs::read_to_string(file) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("read {}", file.display())),
    };
    if existing.contains(MARKER_START) {
        return Ok(());
    }
    let mut output = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .with_context(|| format!("open {}", file.display()))?;
    if !existing.is_empty() && !existing.ends_with('\n') {
        writeln!(&mut output).with_context(|| format!("write {}", file.display()))?;
    }
    output
        .write_all(block.as_bytes())
        .with_context(|| format!("write {}", file.display()))?;
    Ok(())
}

fn shell_quote(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\'', "'\\''");
    format!("'{text}'")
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
