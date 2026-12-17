use thiserror::Error;

/// Engine errors.
#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid object id {value:?}: {reason}; expected 64 hexadecimal characters")]
    InvalidObjectId { value: String, reason: &'static str },

    #[error("invalid tree entry name {name:?}: {reason}; use a single non-empty path component")]
    InvalidTreeName { name: Vec<u8>, reason: &'static str },

    #[error("tree contains duplicate entry {name:?}; remove the duplicate before saving")]
    DuplicateTreeEntry { name: Vec<u8> },

    #[error("tree is too large: {reason}; split the workspace or remove entries")]
    TreeTooLarge { reason: &'static str },

    #[error("malformed tree encoding: {reason}; the stored tree is damaged and cannot be restored")]
    MalformedTree { reason: &'static str },

    #[error(
        "unsupported tree encoding version {version}; use a Flash version that supports this vault"
    )]
    UnsupportedTreeVersion { version: u8 },
}

/// Engine result type.
pub type Result<T> = std::result::Result<T, Error>;
