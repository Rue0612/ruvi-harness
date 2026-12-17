//! Git object ids, checked before they reach a git command line or the batch
//! process.

use std::fmt;

/// Hex digits of a SHA-1 object id. The shim is a SHA-1 repository; a SHA-256
/// repository needs a SHA-256 shim (`docs/cartography-design.md` §2).
pub const OBJECT_ID_HEX_LEN: usize = 40;

/// A full SHA-1 object id: exactly [`OBJECT_ID_HEX_LEN`] lowercase hex digits.
///
/// Only this type reaches git, so no revision syntax (`HEAD`, `@{..}`, `:/`,
/// `^{..}`) and no option (`--…`) written by a repository or an agent can.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId([u8; OBJECT_ID_HEX_LEN]);

/// Text that is not a full lowercase SHA-1 object id.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a full lowercase SHA-1 object id")]
pub struct InvalidObjectId;

impl ObjectId {
    /// Parses exactly [`OBJECT_ID_HEX_LEN`] lowercase hex digits.
    pub fn parse(text: &str) -> Result<Self, InvalidObjectId> {
        Self::from_bytes(text.as_bytes())
    }

    /// Like [`ObjectId::parse`], over raw bytes from git's output.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, InvalidObjectId> {
        let hex: [u8; OBJECT_ID_HEX_LEN] = bytes.try_into().map_err(|_| InvalidObjectId)?;
        if hex
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        {
            Ok(Self(hex))
        } else {
            Err(InvalidObjectId)
        }
    }

    /// The id as hex text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        // Only ASCII hex digits are ever stored.
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectId({})", self.as_str())
    }
}

#[cfg(test)]
#[path = "object_id_tests.rs"]
mod tests;
