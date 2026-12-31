//! What a verification report is valid for: `HEAD` and the content of every
//! changed path (`docs/verification-design.md` §3).

use std::fmt;

use sha2::{Digest, Sha256};

use super::status::{Change, WorktreeStatus};
use crate::memory::anchor::{SHA256_ALGO, tagged_sha256};

/// Length of a SHA-256 digest written as hexadecimal.
pub const SHA256_HEX_LEN: usize = 64;

/// Separates fields in the hashed stream; never part of a path or an id.
const FIELD_SEPARATOR: &[u8] = b"\0";
/// Marks a deleted path in the hashed stream.
const DELETED_MARK: &[u8] = b"deleted";
/// Marks a present path in the hashed stream.
const PRESENT_MARK: &[u8] = b"present";
/// Stands for `HEAD` before the first commit.
const NO_HEAD: &[u8] = b"no-head";

/// A SHA-256 over `HEAD` and the changed paths with their content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fingerprint([u8; 32]);

/// Written as the memory's hashes are: `sha256:<lowercase hex>`.
impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(tagged_sha256(SHA256_ALGO, &self.0).as_str())
    }
}

/// The content of one changed path, as the caller learned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content<'a> {
    /// The SHA-256 of the file, as [`SHA256_HEX_LEN`] hexadecimal digits.
    Digest(&'a str),
    /// The path is deleted.
    Deleted,
    /// The file could not be hashed (not a regular file, unreadable).
    Unknown,
}

/// Whether `text` is a SHA-256 digest in hexadecimal.
#[must_use]
pub fn is_sha256_hex(text: &str) -> bool {
    text.len() == SHA256_HEX_LEN && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl Fingerprint {
    /// The fingerprint of `status` whose changes read as `content` (one per
    /// change, same order). `None` when any content is unknown, the change
    /// list was truncated, or the two lists differ in length: such a
    /// worktree is verified, but never cached.
    #[must_use]
    pub fn of(status: &WorktreeStatus, content: &[Content<'_>]) -> Option<Self> {
        if status.truncated || status.changes.len() != content.len() {
            return None;
        }
        let mut hasher = Sha256::new();
        hasher.update(status.head.as_deref().map_or(NO_HEAD, str::as_bytes));
        for (change, content) in status.changes.iter().zip(content) {
            hash_change(&mut hasher, change, *content)?;
        }
        Some(Self(hasher.finalize().into()))
    }
}

fn hash_change(hasher: &mut Sha256, change: &Change, content: Content<'_>) -> Option<()> {
    hasher.update(FIELD_SEPARATOR);
    hasher.update(change.path.as_bytes());
    hasher.update(FIELD_SEPARATOR);
    match content {
        Content::Deleted => hasher.update(DELETED_MARK),
        Content::Digest(digest) if is_sha256_hex(digest) => {
            hasher.update(PRESENT_MARK);
            hasher.update(FIELD_SEPARATOR);
            hasher.update(digest.to_ascii_lowercase().as_bytes());
        }
        Content::Digest(_) | Content::Unknown => return None,
    }
    Some(())
}

/// Reads the output of `sha256sum -z -- <paths>`: one `<digest>  <path>`
/// (or `<digest> *<path>`) entry per readable file, each ended by NUL.
/// Entries that do not have that shape are left out; their paths stay
/// unknown.
#[must_use]
pub fn parse_sha256sum(stdout: &str) -> Vec<(&str, &str)> {
    const MODE_MARK_LEN: usize = 2;
    const TEXT_MODE: &str = "  ";
    const BINARY_MODE: &str = " *";
    stdout
        .split('\0')
        .filter_map(|entry| {
            let digest = entry.get(..SHA256_HEX_LEN)?;
            let mode = entry.get(SHA256_HEX_LEN..SHA256_HEX_LEN + MODE_MARK_LEN)?;
            let path = entry.get(SHA256_HEX_LEN + MODE_MARK_LEN..)?;
            (is_sha256_hex(digest) && matches!(mode, TEXT_MODE | BINARY_MODE) && !path.is_empty())
                .then_some((path, digest))
        })
        .collect()
}
