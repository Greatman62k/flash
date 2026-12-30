//! The protocol. A request is one op byte and its fields. A reply is a status
//! byte, then the payload or an error message. Numbers are big-endian.

use std::io::{self, Read, Write};

use anyhow::{Result, bail};
use flash_engine::{ObjectId, ObjectKind};

pub const HAS: u8 = 1;
pub const PUT: u8 = 2;
pub const RECORD: u8 = 3;
pub const LIST: u8 = 4;
pub const GET: u8 = 5;

const OK: u8 = 0;
const REFUSED: u8 = 1;
/// The longest path or error message either side will read.
const LARGEST_TEXT: u64 = 16 * 1024 * 1024;

pub fn read_u8(from: &mut impl Read) -> io::Result<u8> {
    let mut byte = [0];
    from.read_exact(&mut byte)?;
    Ok(byte[0])
}

pub fn read_u64(from: &mut impl Read) -> io::Result<u64> {
    let mut bytes = [0; 8];
    from.read_exact(&mut bytes)?;
    Ok(u64::from_be_bytes(bytes))
}

pub fn read_id(from: &mut impl Read) -> io::Result<ObjectId> {
    let mut bytes = [0; 32];
    from.read_exact(&mut bytes)?;
    Ok(ObjectId::from_bytes(bytes))
}

pub fn read_kind(from: &mut impl Read) -> Result<ObjectKind> {
    Ok(match read_u8(from)? {
        0 => ObjectKind::Blob,
        1 => ObjectKind::Tree,
        2 => ObjectKind::Snapshot,
        other => bail!("unknown object kind {other}"),
    })
}

pub fn write_object_name(to: &mut impl Write, kind: ObjectKind, id: ObjectId) -> io::Result<()> {
    let kind = match kind {
        ObjectKind::Blob => 0,
        ObjectKind::Tree => 1,
        ObjectKind::Snapshot => 2,
    };
    to.write_all(&[kind])?;
    to.write_all(id.as_bytes())
}

pub fn write_bytes(to: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    to.write_all(&(bytes.len() as u64).to_be_bytes())?;
    to.write_all(bytes)
}

pub fn read_bytes(from: &mut impl Read) -> Result<Vec<u8>> {
    read_bytes_up_to(from, LARGEST_TEXT)
}

pub fn read_bytes_up_to(from: &mut impl Read, largest: u64) -> Result<Vec<u8>> {
    let len = read_u64(from)?;
    if len > largest {
        bail!("a {len}-byte field is too long");
    }
    let mut bytes = Vec::new();
    from.take(len).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != len {
        bail!("the connection closed early");
    }
    Ok(bytes)
}

pub fn write_reply(to: &mut impl Write, outcome: Result<Vec<u8>>) -> io::Result<()> {
    match outcome {
        Ok(payload) => {
            to.write_all(&[OK])?;
            to.write_all(&payload)
        }
        Err(error) => {
            to.write_all(&[REFUSED])?;
            write_bytes(to, format!("{error:#}").as_bytes())
        }
    }
}

/// Fail with the keeper's own words if it refused.
pub fn read_status(from: &mut impl Read) -> Result<()> {
    match read_u8(from)? {
        OK => Ok(()),
        _ => bail!("keeper: {}", String::from_utf8_lossy(&read_bytes(from)?)),
    }
}
