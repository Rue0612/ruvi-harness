//! Tier 0 surgical coding tools (Wave 1.2, `docs/surgical-tools-design.md`):
//! a compact map of a tree's symbols, reads of one symbol or one line range,
//! and hash-based `UNCHANGED` answers when the agent shows the hash of the
//! text it already holds.
//!
//! Pure data and functions, like [`cartography`](crate::cartography): the
//! daemon hands in a file's text and the symbols indexed **from that same
//! text**, and gets back a bounded, byte-stable result. No I/O, no git, no
//! parser, so the crate stays standalone (`AGENTS.md` rule 4).
//!
//! - [`map`]: `repo_map`, one line per symbol under a byte budget.
//! - [`outline`]: the same tree with less detail, when that is too much.
//! - [`read`]: `read_symbol` and `read_slice`, exact text plus its hash.
//! - [`news`]: what changed in the symbols an agent read.
//! - [`uses`]: `find_uses`, who uses a symbol and what a change may reach.
//! - [`edit`]: anchored edits that refuse to touch text the agent has not
//!   seen in its current form.
//!
//! Content hashes here are `sha256:` over the **exact bytes** returned, not
//! the symbol's `sha256-ast1` hash: `ast1` ignores docs, comments and layout,
//! so it would answer `UNCHANGED` for text the agent has not seen.

pub mod edit;
pub mod map;
pub mod news;
pub mod outline;
pub mod read;
pub mod uses;

use sha2::{Digest, Sha256};

use crate::memory::anchor::{SHA256_ALGO, TaggedHash, tagged_sha256};

/// The `sha256:` hash of `text`'s exact bytes.
#[must_use]
pub fn text_hash(text: &str) -> TaggedHash {
    tagged_sha256(SHA256_ALGO, &Sha256::digest(text.as_bytes()))
}

/// The lines of `text`, each with its own line ending (the last one may
/// have none), so joining a run of them gives back the exact original bytes.
pub(crate) fn lines_with_endings(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod edit_tests;
#[cfg(test)]
#[path = "map_tests.rs"]
mod map_tests;
#[cfg(test)]
#[path = "outline_tests.rs"]
mod outline_tests;
#[cfg(test)]
#[path = "read_tests.rs"]
pub(crate) mod read_tests;
#[cfg(test)]
#[path = "uses_tests.rs"]
mod uses_tests;
