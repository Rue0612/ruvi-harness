//! What a verification report is valid for: `HEAD` and the content of every
//! changed path (`docs/verification-design.md` §3).

use sha2::{Digest, Sha256};

use super::status::{Change, WorktreeStatus};

/// Largest changed file whose content enters a fingerprint. A larger one
/// makes the worktree unfingerprintable, so nothing is cached for it.
pub const MAX_FINGERPRINT_FILE_BYTES: usize = 4 * 1024 * 1024;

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

/// The content of one changed path, as the caller read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content<'a> {
    /// The bytes of the file.
    Bytes(&'a [u8]),
    /// The path is deleted.
    Deleted,
    /// The file could not be read or exceeds [`MAX_FINGERPRINT_FILE_BYTES`].
    Unknown,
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
        Content::Bytes(bytes) if bytes.len() <= MAX_FINGERPRINT_FILE_BYTES => {
            hasher.update(PRESENT_MARK);
            hasher.update(FIELD_SEPARATOR);
            hasher.update(Sha256::digest(bytes));
        }
        Content::Bytes(_) | Content::Unknown => return None,
    }
    Some(())
}
