//! Tagged hashes and code anchors (`docs/memory-design.md` §3 and §5).
//!
//! Pure data and validation: no I/O and no git calls.

use serde::{Deserialize, Serialize};

/// Algorithm tag for SHA-1 hashes (git's default object format).
pub const SHA1_ALGO: &str = "sha1";
/// Algorithm tag for SHA-256 hashes.
pub const SHA256_ALGO: &str = "sha256";
/// Algorithm tag for symbol content hashes: SHA-256 over the `ast1`
/// normalization (`docs/cartography-design.md` §4).
pub const SHA256_AST1_ALGO: &str = "sha256-ast1";
/// Number of lowercase hex digits in a SHA-1 digest.
pub const SHA1_HEX_LEN: usize = 40;
/// Number of lowercase hex digits in a SHA-256 digest.
pub const SHA256_HEX_LEN: usize = 64;
/// Separator between the algorithm tag and the hex digest.
const HASH_SEPARATOR: char = ':';

/// Errors from parsing hashes and validating anchors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnchorError {
    /// The hash is not of the form `<algo>:<hex>`.
    #[error("hash must have the form <algo>:<hex>")]
    MalformedHash,
    /// The algorithm tag is not one of the supported ones.
    #[error("unknown hash algorithm `{0}`")]
    UnknownAlgorithm(String),
    /// The digest length does not match the algorithm.
    #[error("hash digest must be {expected} hex digits, got {actual}")]
    WrongLength {
        /// Required number of hex digits.
        expected: usize,
        /// Number of digits found.
        actual: usize,
    },
    /// The digest contains something other than lowercase hex digits.
    #[error("hash digest must be lowercase hex")]
    NotLowercaseHex,
    /// The path is not a valid repo-relative path.
    #[error("invalid anchor path: {0}")]
    InvalidPath(&'static str),
    /// The symbol qualified name is empty.
    #[error("symbol qualname must not be empty")]
    EmptyQualname,
    /// The symbol kind is empty.
    #[error("symbol kind must not be empty")]
    EmptySymbolKind,
}

/// A hash tagged with its algorithm, for example `sha1:<40 hex>`.
///
/// The tag means a new algorithm is not a format change. Construct it only
/// through [`TaggedHash::parse`]; deserialization goes through it too.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TaggedHash(String);

impl TaggedHash {
    /// Parses `<algo>:<hex>` with a lowercase hex digest of the right length.
    ///
    /// # Errors
    ///
    /// Returns an [`AnchorError`] for a missing separator, an unknown
    /// algorithm, a wrong digest length, or non-lowercase-hex digits.
    pub fn parse(input: &str) -> Result<Self, AnchorError> {
        let (algo, hex) = input
            .split_once(HASH_SEPARATOR)
            .ok_or(AnchorError::MalformedHash)?;
        let expected = match algo {
            SHA1_ALGO => SHA1_HEX_LEN,
            SHA256_ALGO | SHA256_AST1_ALGO => SHA256_HEX_LEN,
            other => return Err(AnchorError::UnknownAlgorithm(other.to_owned())),
        };
        if hex.len() != expected {
            return Err(AnchorError::WrongLength {
                expected,
                actual: hex.len(),
            });
        }
        if !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(AnchorError::NotLowercaseHex);
        }
        Ok(Self(input.to_owned()))
    }

    /// The full tagged string, for example `sha1:abc…`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Formats a SHA-256 digest as `<algo>:<lowercase hex>`.
///
/// Crate-private: `algo` must be a SHA-256 tag, which callers fix at compile
/// time, so the result always passes [`TaggedHash::parse`].
pub(crate) fn tagged_sha256(algo: &'static str, digest: &[u8]) -> TaggedHash {
    use std::fmt::Write as _;
    debug_assert!(matches!(algo, SHA256_ALGO | SHA256_AST1_ALGO));
    debug_assert_eq!(digest.len() * 2, SHA256_HEX_LEN);
    let mut text = String::with_capacity(algo.len() + 1 + SHA256_HEX_LEN);
    text.push_str(algo);
    text.push(HASH_SEPARATOR);
    for byte in digest {
        let _ = write!(text, "{byte:02x}");
    }
    TaggedHash(text)
}

impl TryFrom<String> for TaggedHash {
    type Error = AnchorError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<TaggedHash> for String {
    fn from(hash: TaggedHash) -> Self {
        hash.0
    }
}

/// What a memory note is tied to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Anchor {
    /// A file, identified by its git blob hash.
    File {
        /// Repo-relative, `/`-separated path.
        path: String,
        /// Git blob hash of the file content.
        blob: TaggedHash,
    },
    /// A symbol: stable identity (`qualname` + `symbol_kind`) plus content hash.
    Symbol {
        /// Repo-relative, `/`-separated path of the defining file.
        path: String,
        /// Fully qualified symbol name.
        qualname: String,
        /// Symbol kind, for example `fn`.
        symbol_kind: String,
        /// Whitespace- and comment-insensitive hash of the symbol's syntax tree.
        hash: TaggedHash,
    },
    /// No code anchor; allowed only with decay. Braces, so that serde refuses
    /// unknown fields here too.
    Repo {},
}

impl Anchor {
    /// Checks the path and qualname invariants.
    ///
    /// # Errors
    ///
    /// Returns [`AnchorError::InvalidPath`] when a path is empty, absolute,
    /// contains `..`, a NUL byte or a backslash, and
    /// [`AnchorError::EmptyQualname`] or [`AnchorError::EmptySymbolKind`] for
    /// an empty qualname or symbol kind.
    pub fn validate(&self) -> Result<(), AnchorError> {
        match self {
            Self::File { path, .. } => validate_path(path),
            Self::Symbol {
                path,
                qualname,
                symbol_kind,
                ..
            } => {
                validate_path(path)?;
                if qualname.is_empty() {
                    return Err(AnchorError::EmptyQualname);
                }
                if symbol_kind.is_empty() {
                    return Err(AnchorError::EmptySymbolKind);
                }
                Ok(())
            }
            Self::Repo {} => Ok(()),
        }
    }

    /// Whether the anchor holds in the git tree being queried.
    ///
    /// `current` is the hash the anchored file or symbol has in that tree, or
    /// `None` when the anchor no longer resolves there. Validity is checked
    /// per queried git tree, never via time intervals (design §5): git history
    /// is a graph, so a note has no `[from, until)` range.
    #[must_use]
    pub fn is_valid_in(&self, current: Option<&TaggedHash>) -> bool {
        match self {
            Self::File { blob: expected, .. } | Self::Symbol { hash: expected, .. } => {
                current == Some(expected)
            }
            Self::Repo {} => true,
        }
    }
}

pub(crate) fn validate_path(path: &str) -> Result<(), AnchorError> {
    if path.is_empty() {
        return Err(AnchorError::InvalidPath("empty"));
    }
    if path.contains('\0') {
        return Err(AnchorError::InvalidPath("contains NUL"));
    }
    if path.contains('\\') {
        return Err(AnchorError::InvalidPath("contains backslash"));
    }
    if path.starts_with('/') {
        return Err(AnchorError::InvalidPath("absolute"));
    }
    if path.split('/').any(|c| c == "..") {
        return Err(AnchorError::InvalidPath("contains .."));
    }
    Ok(())
}
