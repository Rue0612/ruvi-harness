//! The review of an agent's turn (`docs/walkthrough-design.md` §2): which
//! files of the change can go to Ruvi's `review/propose`, with what text,
//! and which are left for `git merge`, and why.
//!
//! This module only decides from the two trees' blobs. Checking that the
//! user's current text is still the base text happens in the plugin, which
//! sees open buffers.

mod hidden_lines;
mod plan;

pub use self::hidden_lines::{HiddenLine, hidden_chars, hidden_lines};
pub use self::plan::{BlobSource, build_plan};

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::git_reader::{ObjectId, Skipped};

/// Bytes that git itself scans for a NUL to call a blob binary.
pub const BINARY_PROBE_BYTES: usize = 8000;
/// Files one review proposes at most; the rest are left out.
pub const MAX_REVIEW_FILES: usize = 200;
/// Text bytes one review carries at most; files past it are left out. Ruvi
/// takes at most 8 MiB in one message, and the review goes to Ruvi as one
/// `review/propose`, so this leaves room for JSON escaping and the envelope.
pub const MAX_REVIEW_BYTES: usize = 6 * 1024 * 1024;

/// One file the review proposes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChange {
    /// Create or rewrite `path` with `text`.
    Write {
        /// Path from the root of the repository.
        path: String,
        /// The base blob; `None` when the turn created the file.
        base: Option<ObjectId>,
        /// [`text_sha256`] of the base text; `None` when the turn created the
        /// file. The plugin proposes the file only while the user's text
        /// still hashes to it (or, for a new file, while there is none).
        base_sha256: Option<String>,
        /// The text after the turn.
        text: String,
    },
    /// Delete `path` (Ruvi ADR 0029).
    Delete {
        /// Path from the root of the repository.
        path: String,
        /// The base blob.
        base: ObjectId,
        /// [`text_sha256`] of the base text, which the user's text must
        /// still hash to.
        base_sha256: String,
    },
}

/// Lowercase hex SHA-256 of `text`: how the plugin tells whether the user's
/// text is still the base text without having it sent.
#[must_use]
pub fn text_sha256(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// `bytes` as lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

impl FileChange {
    /// Path from the root of the repository.
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::Write { path, .. } | Self::Delete { path, .. } => path,
        }
    }
}

/// Why a changed file is not in the review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftOutReason {
    /// Binary or not UTF-8 on either side.
    Binary,
    /// Larger than the reader reads on either side.
    TooLarge,
    /// The review already holds [`MAX_REVIEW_FILES`] files or
    /// [`MAX_REVIEW_BYTES`] of text.
    ReviewFull,
    /// The path is now a link or a submodule: showing it as deleted would
    /// hide that.
    Replaced,
    /// The same text with other permissions, which a review can't change.
    Permissions,
}

impl LeftOutReason {
    /// Wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Binary => "binary",
            Self::TooLarge => "too_large",
            Self::ReviewFull => "review_full",
            Self::Replaced => "replaced",
            Self::Permissions => "permissions",
        }
    }

    /// Why, in a few words for the user.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Binary => "binary",
            Self::TooLarge => "too large to review",
            Self::ReviewFull => "the review is full",
            Self::Replaced => "now a link or a submodule",
            Self::Permissions => "only its permissions changed",
        }
    }
}

/// A changed file left out of the review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    /// Path from the root of the repository.
    pub path: String,
    /// Why.
    pub reason: LeftOutReason,
}

/// What a turn's review holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewPlan {
    /// Files to propose, in git's order.
    pub changes: Vec<FileChange>,
    /// Changed files left out, in git's order.
    pub left_out: Vec<LeftOut>,
    /// By path, the lines that bring in invisible characters; not sent to
    /// the plugin, since the map has them.
    pub hidden: BTreeMap<String, Vec<HiddenLine>>,
    /// Paths of the new texts that name an interpreter (`#!`); not sent to
    /// the plugin either.
    pub scripts: BTreeSet<String>,
    /// Entries git's diff left out before this module saw them (symlinks,
    /// submodules, unsafe paths).
    pub skipped: Skipped,
}

impl ReviewPlan {
    /// Whether the turn changed nothing reviewable or listable.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.left_out.is_empty() && self.skipped == Skipped::default()
    }

    /// The plan as sent to the plugin.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let changes: Vec<Value> = self.changes.iter().map(change_json).collect();
        let left_out: Vec<Value> = self
            .left_out
            .iter()
            .map(|l| json!({ "path": l.path, "reason": l.reason.as_str() }))
            .collect();
        let s = &self.skipped;
        json!({
            "changes": changes,
            "leftOut": left_out,
            "skipped": {
                "symlinks": s.symlinks,
                "submodules": s.submodules,
                "unsafePaths": s.unsafe_paths,
                "other": s.other,
            },
        })
    }
}

fn change_json(change: &FileChange) -> Value {
    match change {
        FileChange::Write {
            path,
            base,
            base_sha256,
            text,
        } => json!({
            "path": path,
            "base": base.as_ref().map(ObjectId::as_str),
            "baseSha256": base_sha256,
            "text": text,
        }),
        FileChange::Delete {
            path,
            base,
            base_sha256,
        } => json!({
            "path": path,
            "base": base.as_str(),
            "baseSha256": base_sha256,
            "delete": true,
        }),
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod plan_tests;
