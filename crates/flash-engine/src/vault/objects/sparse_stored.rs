//! A sparse file whose content the vault already holds.
//!
//! Saving a sparse file would write its holes as zeros, which is why one is
//! refused. But if the vault already has a blob with exactly this content, the
//! file takes no new space and there is nothing to refuse. That is the case for
//! a file saved before the sparse check existed once the stat cache is lost,
//! since the file then counts as new again.
//!
//! The content can only be known by reading the file, so it is hashed without
//! being copied: reading holes writes nothing to the vault. A file is hashed
//! only if some stored blob has its length, so a sparse file that is new to the
//! vault is refused straight away and not after reading all of it.

use std::fs::{self, File};
use std::io;
use std::path::Path;

use super::{CapturedBlob, ObjectKind, Vault, current_fingerprints};
use crate::error::Result;
use crate::vault::cache::{FileFingerprint, now_ms};
use crate::vault::fs::{hash_open_file, io_error};

/// What became of a sparse file that might already be stored.
pub(super) enum Stored {
    /// Its content is in the vault, and the file held still while it was read.
    Blob(CapturedBlob),
    /// The vault does not hold its content: saving it would take the space.
    Missing,
    /// The file changed while it was read; the capture should start again.
    Unstable,
}

impl Vault {
    /// Whether any stored blob is `len` bytes long. A cheap way to rule out a
    /// file before reading all of it; a temporary file of that length can make
    /// it say yes when the answer is no, which only costs a read.
    pub(crate) fn has_blob_of_len(&self, len: u64) -> Result<bool> {
        let dir = self.object_dir(ObjectKind::Blob);
        let entries =
            fs::read_dir(&dir).map_err(|error| io_error("read directory", &dir, error))?;
        for entry in entries {
            let entry = entry.map_err(|error| io_error("read directory entry", &dir, error))?;
            match entry.metadata() {
                Ok(metadata) if metadata.is_file() && metadata.len() == len => return Ok(true),
                Ok(_) => {}
                // Renamed or collected while listing.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error("stat", &entry.path(), error)),
            }
        }
        Ok(false)
    }

    /// Look for the content of `file` (the sparse file at `source`, whose
    /// fingerprint was `before` when it was opened) among the stored blobs.
    pub(super) fn capture_stored_sparse(
        &self,
        file: &mut File,
        source: &Path,
        before: FileFingerprint,
        logical: u64,
    ) -> Result<Stored> {
        if !self.has_blob_of_len(logical)? {
            return Ok(Stored::Missing);
        }
        let id = hash_open_file(file, source)?;
        let target = self.object_path(ObjectKind::Blob, id);
        if !self.object_exists(&target)? {
            return Ok(Stored::Missing);
        }
        // The same checks as a copied file gets: the descriptor and the path
        // must still show what was opened, and a file touched within the
        // timestamp tick is read again and must hash the same.
        let (after_fd, after_path) = current_fingerprints(source, file)?;
        if before != after_fd || before != after_path {
            return Ok(Stored::Unstable);
        }
        if before.is_racy(now_ms()) && hash_open_file(file, source)? != id {
            return Ok(Stored::Unstable);
        }
        self.verify_object_cached(ObjectKind::Blob, id)?;
        Ok(Stored::Blob(CapturedBlob {
            id,
            fingerprint: before,
        }))
    }
}
