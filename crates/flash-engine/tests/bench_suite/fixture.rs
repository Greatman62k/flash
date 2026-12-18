//! Workspaces to benchmark against. The layout and contents depend only on
//! the file number, so two runs build the same tree.

use std::env;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use tempfile::TempDir;

/// Sleep this long after writing files so their timestamps are past the racy
/// window, as they would be for a real watcher.
pub const RACY_WAIT: Duration = Duration::from_millis(1300);

const FILES_PER_DIR: u64 = 50;
const DIRS_PER_PARENT: u64 = 40;

/// What `build_workspace` made.
#[derive(Debug, Clone, Copy)]
pub struct Fixture {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
}

/// A scratch directory under `BENCH_DIR` (default: the system temp dir).
/// Set `BENCH_DIR` to a path on the disk you want to measure: `/tmp` is a
/// RAM disk on many systems and hides the cost of fsync.
pub fn bench_root() -> TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix("flash-bench-");
    match env::var_os("BENCH_DIR") {
        Some(dir) => {
            fs::create_dir_all(&dir).expect("create BENCH_DIR");
            builder.tempdir_in(dir).expect("bench dir")
        }
        None => builder.tempdir().expect("bench dir"),
    }
}

/// Incompressible, repeatable bytes.
pub fn content(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

/// Size of file `index`: 80% are 0.5-4 KiB (source files), 18% are 16 KiB,
/// and 2% are 256 KiB (assets), about 10 KiB on average.
pub fn file_len(index: u64) -> usize {
    match index % FILES_PER_DIR {
        0..40 => 512 + (index * 37 % 3584) as usize,
        40..49 => 16 * 1024,
        _ => 256 * 1024,
    }
}

/// Directory number `dir` as a path relative to the workspace.
pub fn dir_rel(dir: u64) -> String {
    format!("p{}/s{}", dir / DIRS_PER_PARENT, dir % DIRS_PER_PARENT)
}

/// File number `index` as a path relative to the workspace.
pub fn file_rel(index: u64) -> String {
    format!("{}/f{index}.dat", dir_rel(index / FILES_PER_DIR))
}

/// Write `files` files into `root`, 50 to a directory.
pub fn build_workspace(root: &Path, files: u64) -> Fixture {
    let dirs = files.div_ceil(FILES_PER_DIR);
    let mut bytes = 0;
    for dir in 0..dirs {
        fs::create_dir_all(root.join(dir_rel(dir))).expect("create directory");
    }
    for index in 0..files {
        let body = content(index, file_len(index));
        bytes += body.len() as u64;
        fs::write(root.join(file_rel(index)), body).expect("write file");
    }
    Fixture { files, dirs, bytes }
}

/// A `.git` directory with the two files Git rewrites on every checkout.
pub fn add_git_dir(root: &Path) {
    let git = root.join(".git");
    fs::create_dir_all(&git).expect("create .git");
    fs::write(git.join("HEAD"), b"ref: refs/heads/main\n").expect("write HEAD");
    fs::write(git.join("index"), content(1, 4096)).expect("write index");
}

/// Bytes under `path`: the sum of file sizes, and the space the disk
/// allocated for them. They differ on filesystems that clone or compress.
pub fn dir_bytes(path: &Path) -> (u64, u64) {
    let (mut apparent, mut allocated) = (0, 0);
    let Ok(entries) = fs::read_dir(path) else {
        return (0, 0);
    };
    for entry in entries.flatten() {
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.is_dir() {
            let (inner_apparent, inner_allocated) = dir_bytes(&entry.path());
            apparent += inner_apparent;
            allocated += inner_allocated;
        } else {
            apparent += meta.len();
            allocated += meta.blocks() * 512;
        }
    }
    (apparent, allocated)
}
