use crate::error::{Error, Result};
use crate::types::ObjectId;

const TREE_MAGIC: &[u8] = b"FLASHTREE";
const TREE_VERSION: u8 = 2;
const TREE_VERSION_V1: u8 = 1;
const MIN_ENTRY_SIZE: usize = 4 + 1 + 32;

/// How a tree entry should be restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    ExecutableFile,
    Directory,
    Symlink,
}

impl EntryKind {
    /// Stable name used in logs and human output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::ExecutableFile => "executable",
            Self::Directory => "directory",
            Self::Symlink => "symlink",
        }
    }

    /// Conservative permission mode used when decoding version 1 trees.
    pub const fn default_mode(self) -> u32 {
        match self {
            Self::File => 0o644,
            Self::ExecutableFile => 0o755,
            Self::Directory => 0o755,
            Self::Symlink => 0o777,
        }
    }

    fn to_byte(self) -> u8 {
        match self {
            Self::File => 0,
            Self::ExecutableFile => 1,
            Self::Directory => 2,
            Self::Symlink => 3,
        }
    }

    fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::File),
            1 => Some(Self::ExecutableFile),
            2 => Some(Self::Directory),
            3 => Some(Self::Symlink),
            _ => None,
        }
    }
}

/// One named entry in a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    name: Vec<u8>,
    kind: EntryKind,
    mode: u32,
    id: ObjectId,
}

impl TreeEntry {
    /// Create an entry with the kind's conservative default mode.
    pub fn new(name: impl Into<Vec<u8>>, kind: EntryKind, id: ObjectId) -> Self {
        Self::with_mode(name, kind, kind.default_mode(), id)
    }

    /// Create an entry with an explicit Unix permission mode.
    pub fn with_mode(name: impl Into<Vec<u8>>, kind: EntryKind, mode: u32, id: ObjectId) -> Self {
        Self {
            name: name.into(),
            kind,
            mode,
            id,
        }
    }

    /// Entry name as raw bytes.
    pub fn name(&self) -> &[u8] {
        &self.name
    }

    /// Entry kind.
    pub const fn kind(&self) -> EntryKind {
        self.kind
    }

    /// Unix permission mode stored with the entry.
    pub const fn mode(&self) -> u32 {
        self.mode
    }

    /// Content address referenced by this entry.
    pub const fn id(&self) -> ObjectId {
        self.id
    }
}

/// A canonical, sorted directory tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    entries: Vec<TreeEntry>,
}

impl Tree {
    /// Build a canonical tree from entries.
    pub fn new(mut entries: Vec<TreeEntry>) -> Result<Self> {
        if entries.len() > u32::MAX as usize {
            return Err(Error::TreeTooLarge {
                reason: "too many entries",
            });
        }
        for entry in &entries {
            validate_name(&entry.name)?;
            validate_mode(entry.mode)?;
        }

        entries.sort_by(|left, right| left.name.cmp(&right.name));
        for pair in entries.windows(2) {
            if pair[0].name == pair[1].name {
                return Err(Error::DuplicateTreeEntry {
                    name: pair[0].name.clone(),
                });
            }
        }

        Ok(Self { entries })
    }

    /// Entries in canonical byte order.
    pub fn entries(&self) -> &[TreeEntry] {
        &self.entries
    }

    /// Canonical binary encoding.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(TREE_MAGIC);
        out.push(TREE_VERSION);
        out.extend_from_slice(&(self.entries.len() as u32).to_be_bytes());
        for entry in &self.entries {
            out.extend_from_slice(&(entry.name.len() as u32).to_be_bytes());
            out.extend_from_slice(&entry.name);
            out.push(entry.kind.to_byte());
            out.extend_from_slice(&entry.mode.to_be_bytes());
            out.extend_from_slice(entry.id.as_bytes());
        }
        out
    }

    /// Content address of the canonical encoding.
    pub fn id(&self) -> ObjectId {
        ObjectId::from_content(&self.encode())
    }

    /// Decode and verify a canonical tree encoding.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut reader = Reader::new(bytes);
        let magic = reader.take(TREE_MAGIC.len())?;
        if magic != TREE_MAGIC {
            return Err(Error::MalformedTree {
                reason: "wrong magic",
            });
        }
        let version = reader.u8()?;
        if version != TREE_VERSION && version != TREE_VERSION_V1 {
            return Err(Error::UnsupportedTreeVersion { version });
        }
        let count = reader.u32()? as usize;
        if count > bytes.len() / MIN_ENTRY_SIZE {
            return Err(Error::MalformedTree {
                reason: "entry count exceeds input size",
            });
        }

        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let name_len = reader.u32()? as usize;
            let name = reader.take(name_len)?.to_vec();
            let kind = EntryKind::from_byte(reader.u8()?).ok_or(Error::MalformedTree {
                reason: "unknown entry kind",
            })?;
            let mode = if version == TREE_VERSION_V1 {
                kind.default_mode()
            } else {
                reader.u32()?
            };
            let id = ObjectId::from_bytes(reader.array32()?);
            entries.push(TreeEntry::with_mode(name, kind, mode, id));
        }
        if !reader.is_empty() {
            return Err(Error::MalformedTree {
                reason: "trailing bytes",
            });
        }

        if !entries.windows(2).all(|pair| pair[0].name <= pair[1].name) {
            return Err(Error::MalformedTree {
                reason: "entries are not canonical",
            });
        }
        let tree = Self::new(entries)?;
        if version == TREE_VERSION && tree.encode() != bytes {
            return Err(Error::MalformedTree {
                reason: "entries are not canonical",
            });
        }
        Ok(tree)
    }
}

fn validate_mode(mode: u32) -> Result<()> {
    if mode <= 0o7777 {
        Ok(())
    } else {
        Err(Error::MalformedTree {
            reason: "permission mode is out of range",
        })
    }
}

fn validate_name(name: &[u8]) -> Result<()> {
    let reason = if name.is_empty() {
        Some("name is empty")
    } else if name == b"." || name == b".." {
        Some("name is a special directory component")
    } else if name.contains(&b'/') {
        Some("name contains a path separator")
    } else if name.contains(&0) {
        Some("name contains a NUL byte")
    } else if name.len() > u32::MAX as usize {
        Some("name is too long")
    } else {
        None
    };

    match reason {
        Some(reason) => Err(Error::InvalidTreeName {
            name: name.to_vec(),
            reason,
        }),
        None => Ok(()),
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self.position.checked_add(len).ok_or(Error::MalformedTree {
            reason: "length overflow",
        })?;
        let slice = self
            .bytes
            .get(self.position..end)
            .ok_or(Error::MalformedTree {
                reason: "truncated input",
            })?;
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8> {
        let bytes = self.take(1)?;
        bytes.first().copied().ok_or(Error::MalformedTree {
            reason: "truncated byte",
        })
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        let array: [u8; 4] = bytes.try_into().map_err(|_| Error::MalformedTree {
            reason: "truncated integer",
        })?;
        Ok(u32::from_be_bytes(array))
    }

    fn array32(&mut self) -> Result<[u8; 32]> {
        let bytes = self.take(32)?;
        bytes.try_into().map_err(|_| Error::MalformedTree {
            reason: "truncated object id",
        })
    }

    fn is_empty(&self) -> bool {
        self.position == self.bytes.len()
    }
}
