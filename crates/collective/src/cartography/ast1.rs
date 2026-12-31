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

/// The `syn` release that `ast1` was made with. It names the scheme in the
/// domain tag, so it stays when the helper pins a newer release that reads the
/// same tokens. A release that changes tokens is a new scheme.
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

/// Writes one token stream's `ast1` encoding (the bytes after the domain
/// tag) into a buffer. Encodings concatenate: a group holding several items
/// encodes as its opening bytes, each item's encoding in order, and its
/// closing byte, so a parent's encoding can be built from its members'
/// without rendering them twice.
#[derive(Debug, Clone, Default)]
pub struct Ast1Encoder {
    bytes: Vec<u8>,
    open_groups: usize,
}

impl Ast1Encoder {
    /// An empty encoding.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: Vec::new(),
            open_groups: 0,
        }
    }

    /// Writes an identifier (keywords included).
    ///
    /// # Errors
    ///
    /// [`Ast1Error::TokenTooLong`] when the name exceeds `u32::MAX` bytes.
    pub fn ident(&mut self, name: &str) -> Result<(), Ast1Error> {
        self.length_prefixed(IDENT_TAG, name)
    }

    /// Writes one punctuation character with its spacing.
    pub fn punct(&mut self, ch: char, spacing: Spacing) {
        self.bytes.push(PUNCT_TAG);
        self.bytes.extend_from_slice(&u32::from(ch).to_le_bytes());
        self.bytes.push(spacing.byte());
    }

    /// Writes a literal in its source spelling (`"a\n"`, `1u8`, `'x'`).
    ///
    /// # Errors
    ///
    /// [`Ast1Error::TokenTooLong`] when the text exceeds `u32::MAX` bytes.
    pub fn literal(&mut self, text: &str) -> Result<(), Ast1Error> {
        self.length_prefixed(LITERAL_TAG, text)
    }

    /// Opens a delimited group; its tokens follow, then [`Self::close_group`].
    pub fn open_group(&mut self, delimiter: Delimiter) {
        self.bytes
            .extend_from_slice(&[GROUP_OPEN_TAG, delimiter.byte()]);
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
        self.bytes.push(GROUP_CLOSE_TAG);
        Ok(())
    }

    /// Ends the stream and returns its encoding.
    ///
    /// # Errors
    ///
    /// [`Ast1Error::UnclosedGroups`] when a group is still open.
    pub fn finish(self) -> Result<Vec<u8>, Ast1Error> {
        if self.open_groups != 0 {
            return Err(Ast1Error::UnclosedGroups(self.open_groups));
        }
        Ok(self.bytes)
    }

    fn length_prefixed(&mut self, tag: u8, text: &str) -> Result<(), Ast1Error> {
        let len = u32::try_from(text.len()).map_err(|_| Ast1Error::TokenTooLong(text.len()))?;
        self.bytes.push(tag);
        self.bytes.extend_from_slice(&len.to_le_bytes());
        self.bytes.extend_from_slice(text.as_bytes());
        Ok(())
    }
}

/// `sha256-ast1:<64 lowercase hex>` of a whole, balanced stream encoding
/// ([`Ast1Encoder::finish`]): SHA-256 over [`AST1_DOMAIN_TAG`] and the
/// bytes.
#[must_use]
pub fn hash_encoded(encoded: &[u8]) -> TaggedHash {
    let mut sha = Sha256::new();
    sha.update(AST1_DOMAIN_TAG);
    sha.update(encoded);
    tagged_sha256(SHA256_AST1_ALGO, &sha.finalize())
}

/// Incremental `ast1` hasher over one symbol's token stream: an
/// [`Ast1Encoder`] hashed by [`hash_encoded`] at the end.
#[derive(Debug, Clone, Default)]
pub struct Ast1Hasher {
    encoder: Ast1Encoder,
}

impl Ast1Hasher {
    /// Starts an empty hash.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            encoder: Ast1Encoder::new(),
        }
    }

    /// Feeds an identifier (keywords included).
    ///
    /// # Errors
    ///
    /// [`Ast1Error::TokenTooLong`] when the name exceeds `u32::MAX` bytes.
    pub fn ident(&mut self, name: &str) -> Result<(), Ast1Error> {
        self.encoder.ident(name)
    }

    /// Feeds one punctuation character with its spacing.
    pub fn punct(&mut self, ch: char, spacing: Spacing) {
        self.encoder.punct(ch, spacing);
    }

    /// Feeds a literal in its source spelling (`"a\n"`, `1u8`, `'x'`).
    ///
    /// # Errors
    ///
    /// [`Ast1Error::TokenTooLong`] when the text exceeds `u32::MAX` bytes.
    pub fn literal(&mut self, text: &str) -> Result<(), Ast1Error> {
        self.encoder.literal(text)
    }

    /// Opens a delimited group; its tokens follow, then [`Self::close_group`].
    pub fn open_group(&mut self, delimiter: Delimiter) {
        self.encoder.open_group(delimiter);
    }

    /// Closes the innermost open group.
    ///
    /// # Errors
    ///
    /// [`Ast1Error::UnmatchedClose`] when no group is open.
    pub fn close_group(&mut self) -> Result<(), Ast1Error> {
        self.encoder.close_group()
    }

    /// Ends the stream and returns `sha256-ast1:<64 lowercase hex>`.
    ///
    /// # Errors
    ///
    /// [`Ast1Error::UnclosedGroups`] when a group is still open.
    pub fn finish(self) -> Result<TaggedHash, Ast1Error> {
        Ok(hash_encoded(&self.encoder.finish()?))
    }
}
