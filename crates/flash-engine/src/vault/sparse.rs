//! Refuse files whose holes would be saved as zeros.
//!
//! A sparse file (a VM disk image, a database preallocated with `truncate`)
//! reports its full length but stores only what was written. Reading it
//! returns zeros for the holes, and Flash stores what it reads, so a 50 GB file
//! with 1 MB of data would take 50 GB of vault. The filesystem's own map of
//! holes (`SEEK_DATA` and `SEEK_HOLE`) says how much of a file is hole, which
//! is what is measured here: allocated size alone would also flag files that a
//! compressing filesystem (btrfs, ZFS, APFS) stores small.
//!
//! Only a file with at least [`REFUSE_HOLE_BYTES`] of holes is called sparse.
//! Smaller ones are read and stored as before. Where the platform or filesystem
//! has no hole map the check does nothing (the file cannot be called sparse).
//! The check runs when a file is opened for capture, which is after the stat
//! cache has said the file is new or changed.
//!
//! A sparse file is refused only if saving it would take space. When the vault
//! already holds the file's content (see `objects/sparse_stored.rs`) it takes
//! none, so it is accepted: that is what keeps a file saved by an earlier
//! version from being refused once the stat cache is lost.
//!
//! The walk over the map is written against [`HoleMap`], so tests can give it
//! a map of their own: files with several extents, and filesystems that cannot
//! answer, cannot always be made on the machine running the tests.

use std::fs::File;
use std::io;
use std::path::Path;

use crate::error::{Error, Result};

/// Holes of this size or more make a file sparse for Flash's purposes.
pub(crate) const REFUSE_HOLE_BYTES: u64 = 1024 * 1024 * 1024;

/// A file found to have [`REFUSE_HOLE_BYTES`] or more of holes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sparse {
    pub(crate) logical: u64,
    pub(crate) holes: u64,
}

impl Sparse {
    /// The refusal, naming `path`.
    pub(crate) fn into_error(self, path: &Path) -> Error {
        Error::SparseFile {
            path: path.to_path_buf(),
            logical: self.logical,
            holes: self.holes,
        }
    }
}

/// Whether saving `path` could be refused for its holes. `path` must be a
/// regular file: opening a FIFO would wait for a writer.
pub fn has_refused_holes(path: &Path) -> Result<bool> {
    let failed = |source| Error::Io {
        action: "inspect",
        path: path.to_path_buf(),
        source,
    };
    let mut file = File::open(path).map_err(failed)?;
    let len = file.metadata().map_err(failed)?.len();
    Ok(inspect(&mut file, len, path)?.is_some())
}

/// One answer from a hole map, in the terms of `lseek`'s `SEEK_DATA` and
/// `SEEK_HOLE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Probe {
    /// The next offset of the kind asked for.
    At(u64),
    /// There is none: nothing but the other kind is left.
    End,
    /// This filesystem has no hole map.
    Unsupported,
}

/// A file's map of data and holes.
pub(crate) trait HoleMap {
    /// The first offset at or after `from` that holds data.
    fn next_data(&mut self, from: u64) -> io::Result<Probe>;
    /// The first offset at or after `from` that is a hole.
    fn next_hole(&mut self, from: u64) -> io::Result<Probe>;
}

/// Bytes in holes in a file of `len` bytes, stopping once `stop_at` is reached.
/// A map that cannot answer counts as no holes at all.
pub(crate) fn hole_bytes_in(map: &mut dyn HoleMap, len: u64, stop_at: u64) -> io::Result<u64> {
    let mut holes = 0u64;
    let mut position = 0u64;
    while position < len && holes < stop_at {
        let data = match map.next_data(position)? {
            Probe::At(data) => data.min(len),
            // Nothing but hole is left.
            Probe::End => len,
            // The file cannot be called sparse.
            Probe::Unsupported => return Ok(0),
        };
        holes = holes.saturating_add(data.saturating_sub(position));
        if data >= len {
            break;
        }
        position = match map.next_hole(data)? {
            Probe::At(end) => end,
            Probe::End => len,
            Probe::Unsupported => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "the hole map answered for data but not for holes",
                ));
            }
        };
        if position <= data {
            // No progress: stop rather than loop.
            break;
        }
    }
    Ok(holes)
}

/// `Some` if `file` (of length `len`) has [`REFUSE_HOLE_BYTES`] or more of
/// holes. The file offset is left at the start.
pub(crate) fn inspect(file: &mut File, len: u64, path: &Path) -> Result<Option<Sparse>> {
    inspect_with(file, len, path, threshold())
}

fn inspect_with(file: &mut File, len: u64, path: &Path, threshold: u64) -> Result<Option<Sparse>> {
    if len < threshold {
        return Ok(None);
    }
    let holes = map::hole_bytes(file, len, threshold).map_err(|error| Error::Io {
        action: "map holes in",
        path: path.to_path_buf(),
        source: error,
    })?;
    Ok((holes >= threshold).then_some(Sparse {
        logical: len,
        holes,
    }))
}

#[cfg(test)]
fn ensure_not_sparse_with(file: &mut File, len: u64, path: &Path, threshold: u64) -> Result<()> {
    match inspect_with(file, len, path, threshold)? {
        Some(sparse) => Err(sparse.into_error(path)),
        None => Ok(()),
    }
}

/// Bytes in holes in a real file, for tests that need to know whether the
/// filesystem reports holes at all (macOS 26 APFS reports none after fsync).
#[cfg(test)]
pub(crate) fn real_hole_bytes(file: &mut File, len: u64) -> io::Result<u64> {
    map::hole_bytes(file, len, u64::MAX)
}

#[cfg(not(test))]
fn threshold() -> u64 {
    REFUSE_HOLE_BYTES
}

#[cfg(test)]
fn threshold() -> u64 {
    match test_threshold::OVERRIDE.load(std::sync::atomic::Ordering::SeqCst) {
        0 => REFUSE_HOLE_BYTES,
        bytes => bytes,
    }
}

/// Lower (or raise) the threshold for the life of the returned guard. Tests
/// that do this take turns, so one never sees another's threshold.
#[cfg(test)]
pub(crate) fn set_threshold_for_test(bytes: u64) -> test_threshold::Guard {
    test_threshold::set(bytes)
}

#[cfg(test)]
mod test_threshold {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    pub(super) static OVERRIDE: AtomicU64 = AtomicU64::new(0);
    static TURN: Mutex<()> = Mutex::new(());

    pub(crate) struct Guard(#[allow(dead_code)] MutexGuard<'static, ()>);

    pub(super) fn set(bytes: u64) -> Guard {
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        OVERRIDE.store(bytes, Ordering::SeqCst);
        Guard(turn)
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            OVERRIDE.store(0, Ordering::SeqCst);
        }
    }
}

#[cfg(all(
    unix,
    any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd"
    )
))]
mod map {
    use std::fs::File;
    use std::io::{self, Seek, SeekFrom};

    use rustix::fs::{SeekFrom as MapSeek, seek};
    use rustix::io::Errno;

    use super::{HoleMap, Probe, hole_bytes_in};

    /// The filesystem's own map of the open file.
    struct FdMap<'a>(&'a File);

    impl HoleMap for FdMap<'_> {
        fn next_data(&mut self, from: u64) -> io::Result<Probe> {
            match seek(self.0, MapSeek::Data(from)) {
                Ok(at) => Ok(Probe::At(at)),
                Err(Errno::NXIO) => Ok(Probe::End),
                Err(Errno::INVAL | Errno::OPNOTSUPP | Errno::NOSYS) => Ok(Probe::Unsupported),
                Err(error) => Err(io::Error::from(error)),
            }
        }

        fn next_hole(&mut self, from: u64) -> io::Result<Probe> {
            match seek(self.0, MapSeek::Hole(from)) {
                Ok(at) => Ok(Probe::At(at)),
                Err(Errno::NXIO) => Ok(Probe::End),
                Err(error) => Err(io::Error::from(error)),
            }
        }
    }

    /// Bytes in holes, stopping once `stop_at` is reached. Seeking moves the
    /// offset, so it is put back at the start whatever happens.
    pub(super) fn hole_bytes(file: &mut File, len: u64, stop_at: u64) -> io::Result<u64> {
        let counted = hole_bytes_in(&mut FdMap(file), len, stop_at);
        let rewound = file.seek(SeekFrom::Start(0)).map(|_| ());
        let holes = counted?;
        rewound?;
        Ok(holes)
    }
}

#[cfg(not(all(
    unix,
    any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd"
    )
)))]
mod map {
    use std::fs::File;
    use std::io;

    pub(super) fn hole_bytes(_file: &mut File, _len: u64, _stop_at: u64) -> io::Result<u64> {
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::{Read, Seek, SeekFrom, Write};

    use tempfile::tempdir;

    use super::*;

    const MIB: u64 = 1024 * 1024;

    /// A file with `data` at the start, a hole, and `data` at the end.
    fn with_hole(dir: &Path, hole: u64) -> (File, u64) {
        let path = dir.join("f");
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)
            .expect("create");
        file.write_all(&[7u8; 8192]).expect("head");
        file.seek(SeekFrom::Start(8192 + hole)).expect("seek");
        file.write_all(&[9u8; 8192]).expect("tail");
        file.sync_all().expect("sync");
        let len = fs::metadata(&path).expect("stat").len();
        (File::open(&path).expect("reopen"), len)
    }

    fn filesystem_reports_holes(dir: &Path) -> bool {
        let (mut file, len) = with_hole(dir, 8 * MIB);
        matches!(real_hole_bytes(&mut file, len), Ok(bytes) if bytes > 0)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_hole_of_the_threshold_or_more_is_refused() {
        let dir = tempdir().expect("temp dir");
        if !filesystem_reports_holes(dir.path()) {
            eprintln!("skipping: this filesystem does not report holes");
            return;
        }
        let (mut file, len) = with_hole(dir.path(), 8 * MIB);
        let error = ensure_not_sparse_with(&mut file, len, Path::new("f"), 4 * MIB)
            .expect_err("sparse")
            .to_string();
        assert!(error.contains("sparse"), "{error}");
    }

    #[test]
    fn a_hole_below_the_threshold_is_allowed() {
        let dir = tempdir().expect("temp dir");
        let (mut file, len) = with_hole(dir.path(), MIB);
        ensure_not_sparse_with(&mut file, len, Path::new("f"), 4 * MIB).expect("allowed");
    }

    #[test]
    fn a_file_written_in_full_is_not_sparse() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("dense");
        fs::write(&path, vec![1u8; (8 * MIB) as usize]).expect("write");
        let mut file = File::open(&path).expect("open");
        ensure_not_sparse_with(&mut file, 8 * MIB, Path::new("dense"), MIB).expect("dense");
    }

    #[test]
    fn a_file_shorter_than_the_threshold_is_not_even_mapped() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("tiny");
        fs::write(&path, b"x").expect("write");
        let mut file = File::open(&path).expect("open");
        ensure_not_sparse_with(&mut file, 1, Path::new("tiny"), MIB).expect("short");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn reading_still_starts_at_the_beginning_after_the_check() {
        let dir = tempdir().expect("temp dir");
        let (mut file, len) = with_hole(dir.path(), 8 * MIB);
        let _ = ensure_not_sparse_with(&mut file, len, Path::new("f"), 4 * MIB);
        let mut first = [0u8; 4];
        file.read_exact(&mut first).expect("read");
        assert_eq!(first, [7, 7, 7, 7]);
    }
}
