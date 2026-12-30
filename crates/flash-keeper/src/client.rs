//! Send snapshots to the keeper and bring them back.

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use anyhow::{Context, Result, bail};
use flash_engine::{EntryKind, ObjectId, ObjectKind, Tree, Vault};

use crate::peer;
use crate::wire;

const LARGEST_LIST: u64 = 1 << 30;

pub struct Client {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Client {
    /// Connect only to the configured keeper uid. A keeper run by this same
    /// user protects nothing and is refused unless `allow_same_user`.
    pub fn connect(socket: &Path, expected_uid: u32, allow_same_user: bool) -> Result<Self> {
        let writer = UnixStream::connect(socket)
            .with_context(|| format!("reach the keeper at {}", socket.display()))?;
        let actual_uid = peer::uid(&writer)?;
        if actual_uid != expected_uid {
            bail!(
                "the keeper at {} runs as uid {actual_uid}, expected keeper uid {expected_uid}",
                socket.display(),
            );
        }
        if !allow_same_user && actual_uid == nix::unistd::geteuid().as_raw() {
            bail!(
                "the keeper at {} runs as you, so it protects nothing",
                socket.display()
            );
        }
        let reader = BufReader::new(writer.try_clone()?);
        Ok(Self { writer, reader })
    }

    pub fn has(&mut self, kind: ObjectKind, id: ObjectId) -> Result<bool> {
        self.writer.write_all(&[wire::HAS])?;
        wire::write_object_name(&mut self.writer, kind, id)?;
        wire::read_status(&mut self.reader)?;
        Ok(wire::read_u8(&mut self.reader)? == 1)
    }

    pub fn put(
        &mut self,
        kind: ObjectKind,
        id: ObjectId,
        len: u64,
        from: &mut impl Read,
    ) -> Result<()> {
        self.writer.write_all(&[wire::PUT])?;
        wire::write_object_name(&mut self.writer, kind, id)?;
        self.writer.write_all(&len.to_be_bytes())?;
        if io::copy(&mut from.take(len), &mut self.writer)? != len {
            bail!("a saved object is shorter than expected");
        }
        wire::read_status(&mut self.reader)
    }

    /// Copy a snapshot and everything it names, then have it recorded.
    pub fn push(&mut self, vault: &Vault, snapshot: ObjectId, project: &Path) -> Result<()> {
        let root = vault.read_snapshot(snapshot)?.root;
        self.push_tree(vault, root)?;
        self.push_object(vault, ObjectKind::Snapshot, snapshot)?;
        self.writer.write_all(&[wire::RECORD])?;
        self.writer.write_all(snapshot.as_bytes())?;
        wire::write_bytes(&mut self.writer, project.as_os_str().as_encoded_bytes())?;
        wire::read_status(&mut self.reader)
    }

    /// Children first, so a tree the keeper holds never needs walking again.
    fn push_tree(&mut self, vault: &Vault, id: ObjectId) -> Result<()> {
        if self.has(ObjectKind::Tree, id)? {
            return Ok(());
        }
        let tree = Tree::decode(&vault.read_object(ObjectKind::Tree, id)?)?;
        for entry in tree.entries() {
            if entry.kind() == EntryKind::Directory {
                self.push_tree(vault, entry.id())?;
            } else {
                self.push_object(vault, ObjectKind::Blob, entry.id())?;
            }
        }
        self.push_object(vault, ObjectKind::Tree, id)
    }

    fn push_object(&mut self, vault: &Vault, kind: ObjectKind, id: ObjectId) -> Result<()> {
        if self.has(kind, id)? {
            return Ok(());
        }
        let mut file = File::open(vault.object_path(kind, id))
            .with_context(|| format!("open saved object {id}"))?;
        let len = file.metadata()?.len();
        self.put(kind, id, len, &mut file)
    }

    pub fn list(&mut self) -> Result<String> {
        self.writer.write_all(&[wire::LIST])?;
        wire::read_status(&mut self.reader)?;
        // The list outgrows the limit on other fields as history grows.
        let lines = wire::read_bytes_up_to(&mut self.reader, LARGEST_LIST)?;
        Ok(String::from_utf8_lossy(&lines).into_owned())
    }

    /// Fill `into`, an empty vault, with one snapshot, checking every object.
    pub fn fetch(&mut self, snapshot: ObjectId, into: &Vault) -> Result<()> {
        self.fetch_object(into, ObjectKind::Snapshot, snapshot)?;
        let root = into.read_snapshot(snapshot)?.root;
        self.fetch_tree(into, root)
    }

    fn fetch_tree(&mut self, into: &Vault, id: ObjectId) -> Result<()> {
        self.fetch_object(into, ObjectKind::Tree, id)?;
        let tree = Tree::decode(&into.read_object(ObjectKind::Tree, id)?)?;
        for entry in tree.entries() {
            if entry.kind() == EntryKind::Directory {
                self.fetch_tree(into, entry.id())?;
            } else {
                self.fetch_object(into, ObjectKind::Blob, entry.id())?;
            }
        }
        Ok(())
    }

    fn fetch_object(&mut self, into: &Vault, kind: ObjectKind, id: ObjectId) -> Result<()> {
        if into.object_path(kind, id).is_file() {
            return Ok(());
        }
        self.writer.write_all(&[wire::GET])?;
        wire::write_object_name(&mut self.writer, kind, id)?;
        wire::read_status(&mut self.reader)?;
        let len = wire::read_u64(&mut self.reader)?;
        let temp = into.root().join("incoming");
        let mut file = File::create(&temp).context("create incoming file")?;
        if io::copy(&mut (&mut self.reader).take(len), &mut file)? != len {
            bail!("the keeper closed the connection early");
        }
        drop(file);
        let actual = if kind == ObjectKind::Blob {
            into.put_blob_from_file(&temp)?
        } else {
            into.put_bytes(kind, &fs::read(&temp)?)?
        };
        fs::remove_file(&temp).context("remove incoming file")?;
        if actual != id {
            bail!("the keeper sent content that does not match {id}");
        }
        Ok(())
    }
}
