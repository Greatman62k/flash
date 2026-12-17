use crate::error::{Error, Result};
use crate::types::{ObjectId, Snapshot, SnapshotKind};

const SNAPSHOT_MAGIC: &[u8] = b"FLASHSNAP";
const SNAPSHOT_VERSION: u8 = 1;

pub(crate) fn encode_snapshot(snapshot: &Snapshot) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(SNAPSHOT_MAGIC);
    out.push(SNAPSHOT_VERSION);
    out.extend_from_slice(snapshot.root.as_bytes());
    match snapshot.parent {
        Some(parent) => {
            out.push(1);
            out.extend_from_slice(parent.as_bytes());
        }
        None => out.push(0),
    }
    out.extend_from_slice(&snapshot.time_ms.to_be_bytes());
    out.push(kind_to_byte(snapshot.kind));
    match &snapshot.label {
        Some(label) => {
            out.push(1);
            let bytes = label.as_bytes();
            out.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
            out.extend_from_slice(bytes);
        }
        None => out.push(0),
    }
    out
}

pub(crate) fn decode_snapshot(bytes: &[u8]) -> Result<Snapshot> {
    let mut reader = Reader::new(bytes);
    if reader.take(SNAPSHOT_MAGIC.len())? != SNAPSHOT_MAGIC {
        return Err(Error::MalformedSnapshot {
            reason: "wrong magic",
        });
    }
    let version = reader.u8()?;
    if version != SNAPSHOT_VERSION {
        return Err(Error::UnsupportedSnapshotVersion { version });
    }
    let root = ObjectId::from_bytes(reader.array32()?);
    let parent = match reader.u8()? {
        0 => None,
        1 => Some(ObjectId::from_bytes(reader.array32()?)),
        _ => {
            return Err(Error::MalformedSnapshot {
                reason: "invalid parent flag",
            });
        }
    };
    let time_ms = reader.u64()?;
    let kind = kind_from_byte(reader.u8()?).ok_or(Error::MalformedSnapshot {
        reason: "unknown snapshot kind",
    })?;
    let label = match reader.u8()? {
        0 => None,
        1 => {
            let length = usize::try_from(reader.u64()?).map_err(|_| Error::MalformedSnapshot {
                reason: "label length overflow",
            })?;
            let bytes = reader.take(length)?;
            Some(
                String::from_utf8(bytes.to_vec()).map_err(|_| Error::MalformedSnapshot {
                    reason: "label is not valid UTF-8",
                })?,
            )
        }
        _ => {
            return Err(Error::MalformedSnapshot {
                reason: "invalid label flag",
            });
        }
    };
    if !reader.is_empty() {
        return Err(Error::MalformedSnapshot {
            reason: "trailing bytes",
        });
    }
    Ok(Snapshot {
        root,
        parent,
        time_ms,
        kind,
        label,
    })
}

fn kind_to_byte(kind: SnapshotKind) -> u8 {
    match kind {
        SnapshotKind::Baseline => 0,
        SnapshotKind::Auto => 1,
        SnapshotKind::Guard => 2,
        SnapshotKind::Manual => 3,
        SnapshotKind::PreRestore => 4,
    }
}

fn kind_from_byte(byte: u8) -> Option<SnapshotKind> {
    match byte {
        0 => Some(SnapshotKind::Baseline),
        1 => Some(SnapshotKind::Auto),
        2 => Some(SnapshotKind::Guard),
        3 => Some(SnapshotKind::Manual),
        4 => Some(SnapshotKind::PreRestore),
        _ => None,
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
        let end = self
            .position
            .checked_add(len)
            .ok_or(Error::MalformedSnapshot {
                reason: "length overflow",
            })?;
        let slice = self
            .bytes
            .get(self.position..end)
            .ok_or(Error::MalformedSnapshot {
                reason: "truncated input",
            })?;
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8> {
        let bytes = self.take(1)?;
        bytes.first().copied().ok_or(Error::MalformedSnapshot {
            reason: "truncated byte",
        })
    }

    fn u64(&mut self) -> Result<u64> {
        let bytes = self.take(8)?;
        let array: [u8; 8] = bytes.try_into().map_err(|_| Error::MalformedSnapshot {
            reason: "truncated integer",
        })?;
        Ok(u64::from_be_bytes(array))
    }

    fn array32(&mut self) -> Result<[u8; 32]> {
        let bytes = self.take(32)?;
        bytes.try_into().map_err(|_| Error::MalformedSnapshot {
            reason: "truncated object id",
        })
    }

    fn is_empty(&self) -> bool {
        self.position == self.bytes.len()
    }
}
