//! The `ast1` symbol content hash (`docs/cartography-design.md` §4).
//!
//! The confined parser helper normalizes a symbol's item (doc attributes
//! removed, rendered back to tokens) and feeds the resulting token stream,
//! depth first, into an [`Ast1Hasher`]. This module owns the byte encoding,
//! the domain tag and the text form `sha256-ast1:<64 hex>`, so the scheme is
//! defined once, without a parser dependency, and tested on its own.
//!
//! Encoding per token:
//!
//! | Token | Bytes |
//! |---|---|
//! | identifier | [`IDENT_TAG`], `u32le(len)`, UTF-8 name |
//! | punctuation | [`PUNCT_TAG`], `u32le(char)`, [`SPACING_ALONE`] or [`SPACING_JOINT`] |
//! | literal | [`LITERAL_TAG`], `u32le(len)`, source spelling |
//! | group | [`GROUP_OPEN_TAG`], delimiter byte, inner tokens, [`GROUP_CLOSE_TAG`] |
//!
//! The stream is prefixed with [`AST1_DOMAIN_TAG`] and hashed with SHA-256.
//! Whitespace, comments and docs never reach the stream, so formatting and
//! doc edits keep the hash; any other token change gives a new one. Any
//! change to this encoding or to the parser pin is a new scheme (`ast2`),
//! never a silent drift: the golden vectors in the tests guard it.

use sha2::{Digest, Sha256};

use crate::memory::anchor::{SHA256_AST1_ALGO, TaggedHash, tagged_sha256};

/// Name of this normalization scheme.
pub const AST1_SCHEME: &str = "ast1";

/// Exact parser release the helper pins (`syn = "=3.0.10"`). Part of the
/// domain tag: a parser bump that changes tokens is a scheme change.
pub const AST1_PARSER_PIN: &str = "syn-3.0.10";

/// Domain separation prefix hashed before the first token:
/// `ruvi-symbol-hash`, [`AST1_SCHEME`] and [`AST1_PARSER_PIN`], each followed
/// by a NUL byte.
pub const AST1_DOMAIN_TAG: &[u8] = b"ruvi-symbol-hash\0ast1\0syn-3.0.10\0";

/// Leading byte of an identifier token.
pub const IDENT_TAG: u8 = 0x01;
/// Leading byte of a punctuation token.
pub const PUNCT_TAG: u8 = 0x02;
/// Leading byte of a literal token.
pub const LITERAL_TAG: u8 = 0x03;
/// Leading byte of a delimited group.
pub const GROUP_OPEN_TAG: u8 = 0x04;
/// Byte that ends a delimited group.
pub const GROUP_CLOSE_TAG: u8 = 0x05;
/// Spacing byte of a punctuation character not joined to the next one.
pub const SPACING_ALONE: u8 = 0x00;
/// Spacing byte of a punctuation character joined to the next one (`::`).
pub const SPACING_JOINT: u8 = 0x01;

/// Whether a punctuation character is joined to the following one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spacing {
    /// Followed by whitespace, another token kind, or the end of the stream.
    Alone,
    /// Immediately followed by another punctuation character.
    Joint,
}

impl Spacing {
    const fn byte(self) -> u8 {
        match self {
            Self::Alone => SPACING_ALONE,
            Self::Joint => SPACING_JOINT,
        }
    }
}

/// The delimiter of a token group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delimiter {
    /// `( … )`
    Parenthesis,
    /// `{ … }`
    Brace,
    /// `[ … ]`
    Bracket,
    /// An invisible group (from macro expansion).
    None,
}

impl Delimiter {
    /// The byte written after [`GROUP_OPEN_TAG`]: the ASCII opening
    /// character, or `0x00` for an invisible group.
    #[must_use]
    pub const fn byte(self) -> u8 {
        match self {
            Self::Parenthesis => b'(',
            Self::Brace => b'{',
            Self::Bracket => b'[',
            Self::None => 0x00,
        }
    }
}

/// Errors from feeding a malformed token stream.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Ast1Error {
    /// An identifier or literal is longer than a `u32` length prefix holds.
    #[error("token of {0} bytes does not fit the u32 length prefix")]
    TokenTooLong(usize),
    /// A group was closed that was never opened.
    #[error("group closed without a matching open")]
    UnmatchedClose,
    /// The stream ended with groups still open.
    #[error("{0} group(s) still open at the end of the stream")]
    UnclosedGroups(usize),
}

/// Incremental `ast1` hasher over one symbol's token stream.
#[derive(Debug, Clone)]
pub struct Ast1Hasher {
    sha: Sha256,
    open_groups: usize,
}

impl Default for Ast1Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Ast1Hasher {
    /// Starts a hash with the domain tag already written.
    #[must_use]
    pub fn new() -> Self {
        let mut sha = Sha256::new();
        sha.update(AST1_DOMAIN_TAG);
        Self {
            sha,
            open_groups: 0,
        }
    }

    /// Feeds an identifier (keywords included).
    ///
    /// # Errors
    ///
    /// [`Ast1Error::TokenTooLong`] when the name exceeds `u32::MAX` bytes.
    pub fn ident(&mut self, name: &str) -> Result<(), Ast1Error> {
        self.length_prefixed(IDENT_TAG, name)
    }

    /// Feeds one punctuation character with its spacing.
    pub fn punct(&mut self, ch: char, spacing: Spacing) {
        self.sha.update([PUNCT_TAG]);
        self.sha.update(u32::from(ch).to_le_bytes());
        self.sha.update([spacing.byte()]);
    }

    /// Feeds a literal in its source spelling (`"a\n"`, `1u8`, `'x'`).
    ///
    /// # Errors
    ///
    /// [`Ast1Error::TokenTooLong`] when the text exceeds `u32::MAX` bytes.
    pub fn literal(&mut self, text: &str) -> Result<(), Ast1Error> {
        self.length_prefixed(LITERAL_TAG, text)
    }

    /// Opens a delimited group; its tokens follow, then [`Self::close_group`].
    pub fn open_group(&mut self, delimiter: Delimiter) {
        self.sha.update([GROUP_OPEN_TAG, delimiter.byte()]);
        self.open_groups += 1;
    }

    /// Closes the innermost open group.
    ///
    /// # Errors
    ///
    /// [`Ast1Error::UnmatchedClose`] when no group is open.
    pub fn close_group(&mut self) -> Result<(), Ast1Error> {
        self.open_groups = self
            .open_groups
            .checked_sub(1)
            .ok_or(Ast1Error::UnmatchedClose)?;
        self.sha.update([GROUP_CLOSE_TAG]);
        Ok(())
    }

    /// Ends the stream and returns `sha256-ast1:<64 lowercase hex>`.
    ///
    /// # Errors
    ///
    /// [`Ast1Error::UnclosedGroups`] when a group is still open.
    pub fn finish(self) -> Result<TaggedHash, Ast1Error> {
        if self.open_groups != 0 {
            return Err(Ast1Error::UnclosedGroups(self.open_groups));
        }
        Ok(tagged_sha256(SHA256_AST1_ALGO, &self.sha.finalize()))
    }

    fn length_prefixed(&mut self, tag: u8, text: &str) -> Result<(), Ast1Error> {
        let len = u32::try_from(text.len()).map_err(|_| Ast1Error::TokenTooLong(text.len()))?;
        self.sha.update([tag]);
        self.sha.update(len.to_le_bytes());
        self.sha.update(text.as_bytes());
        Ok(())
    }
}
