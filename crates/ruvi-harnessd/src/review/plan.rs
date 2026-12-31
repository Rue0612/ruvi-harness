//! Builds a [`ReviewPlan`] from the changed files between two trees.

use super::{
    BINARY_PROBE_BYTES, FileChange, LeftOut, LeftOutReason, MAX_REVIEW_BYTES, MAX_REVIEW_FILES,
    ReviewPlan, hidden_lines, text_sha256,
};
use crate::git_reader::{BlobRead, GitReadError, GitReader, ObjectId, SharedReader, TreeDiff};

/// Where blob bytes come from: the confined [`GitReader`], or a map in tests.
pub trait BlobSource {
    /// The bytes of `blob`, unless it is too large to read.
    ///
    /// # Errors
    /// When the blob cannot be read.
    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError>;
}

impl BlobSource for GitReader {
    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        Self::read_blob(self, blob)
    }
}

impl<R, O> BlobSource for SharedReader<R, O>
where
    R: BlobSource,
    O: Fn() -> Result<R, GitReadError>,
{
    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        self.request(|reader| reader.read_blob(blob))
    }
}

/// One side of a change, read.
enum Side {
    Absent,
    Text(String),
    Left(LeftOutReason),
}

/// The review of `diff`: each changed regular file becomes a write, a
/// delete, or a left-out entry.
///
/// # Errors
/// When a blob cannot be read.
pub fn build_plan(
    source: &mut impl BlobSource,
    diff: TreeDiff,
) -> Result<ReviewPlan, GitReadError> {
    let mut plan = ReviewPlan {
        skipped: diff.skipped,
        ..ReviewPlan::default()
    };
    let mut bytes = 0usize;
    for change in diff.changes {
        let path = change.path;
        if plan.changes.len() >= MAX_REVIEW_FILES {
            plan.left_out.push(left(path, LeftOutReason::ReviewFull));
            continue;
        }
        if change.replaced {
            plan.left_out.push(left(path, LeftOutReason::Replaced));
            continue;
        }
        if change.old == change.new {
            plan.left_out.push(left(path, LeftOutReason::Permissions));
            continue;
        }
        let old = read_side(source, change.old)?;
        let new = read_side(source, change.new)?;
        let proposed = match (change.old, old, new) {
            (_, Side::Left(reason), _) | (_, _, Side::Left(reason)) => Err(reason),
            (Some(base), Side::Text(old), Side::Absent) => Ok(FileChange::Delete {
                path: path.clone(),
                base,
                base_sha256: text_sha256(&old),
            }),
            (base, old, Side::Text(text)) => {
                let old = match old {
                    Side::Text(old) => Some(old),
                    Side::Absent | Side::Left(_) => None,
                };
                let hidden = hidden_lines(old.as_deref().unwrap_or_default(), &text);
                if !hidden.is_empty() {
                    plan.hidden.insert(path.clone(), hidden);
                }
                if names_interpreter(&text) {
                    plan.scripts.insert(path.clone());
                }
                Ok(FileChange::Write {
                    path: path.clone(),
                    base,
                    base_sha256: old.as_deref().map(text_sha256),
                    text,
                })
            }
            // Both sides absent: git reported no regular file on either side.
            (_, _, Side::Absent) => continue,
        };
        match proposed {
            Ok(change) => {
                let size = match &change {
                    FileChange::Write { text, .. } => text.len(),
                    FileChange::Delete { .. } => 0,
                };
                if bytes + size > MAX_REVIEW_BYTES {
                    plan.left_out.push(left(path, LeftOutReason::ReviewFull));
                } else {
                    bytes += size;
                    plan.changes.push(change);
                }
            }
            Err(reason) => plan.left_out.push(left(path, reason)),
        }
    }
    Ok(plan)
}

/// Whether `text` opens with `#!` and a program; `#![` opens Rust attributes.
fn names_interpreter(text: &str) -> bool {
    text.strip_prefix("#!")
        .is_some_and(|rest| !rest.trim_start().starts_with('['))
}

fn left(path: String, reason: LeftOutReason) -> LeftOut {
    LeftOut { path, reason }
}

fn read_side(source: &mut impl BlobSource, blob: Option<ObjectId>) -> Result<Side, GitReadError> {
    let Some(blob) = blob else {
        return Ok(Side::Absent);
    };
    Ok(match source.read_blob(blob)? {
        BlobRead::TooLarge { .. } => Side::Left(LeftOutReason::TooLarge),
        BlobRead::Bytes(bytes) => {
            as_text(bytes).map_or(Side::Left(LeftOutReason::Binary), Side::Text)
        }
    })
}

/// The blob as text, unless git would call it binary or it is not UTF-8.
fn as_text(bytes: Vec<u8>) -> Option<String> {
    let probe = &bytes[..bytes.len().min(BINARY_PROBE_BYTES)];
    if probe.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}
