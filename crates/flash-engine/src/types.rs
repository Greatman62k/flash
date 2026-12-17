use std::fmt;
use std::fmt::Write as _;

use crate::error::{Error, Result};

/// A BLAKE3 content address.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId([u8; 32]);

impl ObjectId {
    /// Number of bytes in an object id.
    pub const BYTE_LEN: usize = 32;
    /// Number of hexadecimal characters in an object id.
    pub const HEX_LEN: usize = 64;

    /// Build an id from raw hash bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Hash content with BLAKE3.
    pub fn from_content(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    /// Return the raw hash bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Format the id as lowercase hexadecimal.
    pub fn to_hex(&self) -> String {
        let mut out = String::with_capacity(Self::HEX_LEN);
        for byte in self.0 {
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    }

    /// Parse a 64-character hexadecimal id.
    pub fn from_hex(value: &str) -> Result<Self> {
        if value.len() != Self::HEX_LEN {
            return Err(Error::InvalidObjectId {
                value: value.to_owned(),
                reason: "wrong length",
            });
        }

        let bytes = value.as_bytes();
        let mut out = [0u8; Self::BYTE_LEN];
        for (index, slot) in out.iter_mut().enumerate() {
            let high = hex_nibble(bytes[index * 2]).ok_or_else(|| Error::InvalidObjectId {
                value: value.to_owned(),
                reason: "non-hexadecimal character",
            })?;
            let low = hex_nibble(bytes[index * 2 + 1]).ok_or_else(|| Error::InvalidObjectId {
                value: value.to_owned(),
                reason: "non-hexadecimal character",
            })?;
            *slot = (high << 4) | low;
        }
        Ok(Self(out))
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectId({self})")
    }
}

/// Why a snapshot was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotKind {
    Baseline,
    Auto,
    Guard,
    Manual,
    PreRestore,
}

impl SnapshotKind {
    /// Stable name used in logs and stored snapshots.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Auto => "auto",
            Self::Guard => "guard",
            Self::Manual => "manual",
            Self::PreRestore => "pre-restore",
        }
    }
}

/// Plain snapshot metadata; encoding is added by the vault layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub root: ObjectId,
    pub parent: Option<ObjectId>,
    pub time_ms: u64,
    pub kind: SnapshotKind,
    pub label: Option<String>,
}
