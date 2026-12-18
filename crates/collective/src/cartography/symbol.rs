//! Symbols of one file, as the parser helper reports them
//! (`docs/cartography-design.md` §4, Identity).
//!
//! A symbol's identity is its file-local `qualname` plus a harness-defined
//! [`SymbolKind`]; its content is an `ast1` hash. The helper's output comes
//! from hostile source code, so [`FileSymbols::new`] validates every record
//! and caps the list before anything else uses it. Two symbols with the same
//! identity in one file (for example `cfg` variants) are **unanchorable**:
//! lookups refuse them instead of picking one by position (fail closed).

use std::collections::HashMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::memory::anchor::{Anchor, AnchorError, SHA256_AST1_ALGO, TaggedHash, validate_path};

/// Most symbols accepted for one file. More means hostile or generated code,
/// and the whole file is refused rather than truncated.
pub const MAX_SYMBOLS_PER_FILE: usize = 16_384;

/// Longest accepted qualified name, in bytes.
pub const MAX_QUALNAME_BYTES: usize = 1024;

/// Separator between the nesting levels of a qualified name.
pub const QUALNAME_SEPARATOR: &str = "::";

/// Harness-defined symbol kinds. Not parser node names, so a parser update
/// cannot change a symbol's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolKind {
    /// A free function.
    Fn,
    /// A function inside an `impl` or `trait`.
    Method,
    /// A `struct`.
    Struct,
    /// An `enum`.
    Enum,
    /// A `union`.
    Union,
    /// A `trait`.
    Trait,
    /// An `impl` block.
    Impl,
    /// A `const` item.
    Const,
    /// A `static` item.
    Static,
    /// A `type` alias or associated type.
    Type,
    /// A `mod`.
    Mod,
    /// A `macro_rules!` definition.
    Macro,
}

impl SymbolKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 12] = [
        Self::Fn,
        Self::Method,
        Self::Struct,
        Self::Enum,
        Self::Union,
        Self::Trait,
        Self::Impl,
        Self::Const,
        Self::Static,
        Self::Type,
        Self::Mod,
        Self::Macro,
    ];

    /// The stable name used in anchors, for example `fn`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fn => "fn",
            Self::Method => "method",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Union => "union",
            Self::Trait => "trait",
            Self::Impl => "impl",
            Self::Const => "const",
            Self::Static => "static",
            Self::Type => "type",
            Self::Mod => "mod",
            Self::Macro => "macro",
        }
    }

    /// Parses a name produced by [`Self::as_str`].
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }
}

impl fmt::Display for SymbolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 1-based, inclusive line range of a symbol in its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineSpan {
    /// First line.
    pub start: u32,
    /// Last line, not before `start`.
    pub end: u32,
}

/// One symbol as reported by the parser helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolRecord {
    /// File-local nesting path, `::`-joined (`Store::save`,
    /// `<CollectiveStore as Store>::save`, `tests::roundtrip`).
    pub qualname: String,
    /// Harness kind.
    pub kind: SymbolKind,
    /// `sha256-ast1:` content hash.
    pub hash: TaggedHash,
    /// Where the symbol is, for pointers into the file.
    pub lines: LineSpan,
}

/// Why a reported symbol list was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SymbolError {
    /// The file path is not a valid repo-relative path.
    #[error(transparent)]
    Path(#[from] AnchorError),
    /// More than [`MAX_SYMBOLS_PER_FILE`] symbols.
    #[error("{0} symbols exceed the per-file cap")]
    TooManySymbols(usize),
    /// A qualified name is empty, too long, has an empty `::` segment or a
    /// control character.
    #[error("invalid qualname at symbol {index}: {reason}")]
    InvalidQualname {
        /// Position of the record in the reported list.
        index: usize,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A hash is not tagged `sha256-ast1`.
    #[error("symbol {0} hash is not a sha256-ast1 hash")]
    WrongHashScheme(usize),
    /// A line span starts at 0 or ends before it starts.
    #[error("symbol {0} has an invalid line span")]
    InvalidLines(usize),
}

/// Why a symbol cannot serve as a memory anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unanchorable {
    /// No symbol with that identity in the file.
    #[error("no such symbol in this file")]
    NotFound,
    /// Several symbols share the identity; none is picked.
    #[error("{0} symbols share this identity")]
    Ambiguous(usize),
}

#[derive(Debug, Clone, Copy)]
enum Slot {
    Unique(usize),
    Ambiguous(usize),
}

/// The validated symbols of one file.
#[derive(Debug, Clone)]
pub struct FileSymbols {
    path: String,
    symbols: Vec<SymbolRecord>,
    by_identity: HashMap<(String, SymbolKind), Slot>,
}

impl FileSymbols {
    /// Validates a reported symbol list for `path`.
    ///
    /// # Errors
    ///
    /// A [`SymbolError`] for an invalid path, too many symbols, or any invalid
    /// record. The whole file is refused: a partial list is never kept.
    pub fn new(path: String, symbols: Vec<SymbolRecord>) -> Result<Self, SymbolError> {
        validate_path(&path)?;
        validate_records(&symbols)?;
        let mut by_identity = HashMap::with_capacity(symbols.len());
        for (index, symbol) in symbols.iter().enumerate() {
            by_identity
                .entry((symbol.qualname.clone(), symbol.kind))
                .and_modify(|slot| {
                    *slot = match *slot {
                        Slot::Unique(_) => Slot::Ambiguous(2),
                        Slot::Ambiguous(count) => Slot::Ambiguous(count + 1),
                    };
                })
                .or_insert(Slot::Unique(index));
        }
        Ok(Self {
            path,
            symbols,
            by_identity,
        })
    }

    /// The repo-relative file path.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Every symbol, in the order the helper reported them.
    #[must_use]
    pub fn symbols(&self) -> &[SymbolRecord] {
        &self.symbols
    }

    /// The single symbol with this identity.
    ///
    /// # Errors
    ///
    /// [`Unanchorable`] when it is missing or ambiguous.
    pub fn lookup(&self, qualname: &str, kind: SymbolKind) -> Result<&SymbolRecord, Unanchorable> {
        match self.by_identity.get(&(qualname.to_owned(), kind)) {
            None => Err(Unanchorable::NotFound),
            Some(Slot::Ambiguous(count)) => Err(Unanchorable::Ambiguous(*count)),
            Some(Slot::Unique(index)) => Ok(&self.symbols[*index]),
        }
    }

    /// A `symbol` memory anchor for this identity at its current hash.
    ///
    /// # Errors
    ///
    /// [`Unanchorable`] when the symbol is missing or ambiguous.
    pub fn anchor(&self, qualname: &str, kind: SymbolKind) -> Result<Anchor, Unanchorable> {
        let symbol = self.lookup(qualname, kind)?;
        Ok(Anchor::Symbol {
            path: self.path.clone(),
            qualname: symbol.qualname.clone(),
            symbol_kind: kind.as_str().to_owned(),
            hash: symbol.hash.clone(),
        })
    }

    /// The hash to pass to [`Anchor::is_valid_in`] for a `symbol` anchor in
    /// this file, or `None` when it does not resolve here (missing,
    /// ambiguous, other path or unknown kind), so the anchor fails closed.
    #[must_use]
    pub fn current_hash(&self, anchor: &Anchor) -> Option<&TaggedHash> {
        let Anchor::Symbol {
            path,
            qualname,
            symbol_kind,
            ..
        } = anchor
        else {
            return None;
        };
        if *path != self.path {
            return None;
        }
        let kind = SymbolKind::from_name(symbol_kind)?;
        self.lookup(qualname, kind).ok().map(|symbol| &symbol.hash)
    }
}

/// Checks a symbol list against the per-file caps and the record rules,
/// without a path. [`FileSymbols::new`] runs it; the parser helper runs it
/// too, so it refuses a file itself instead of sending a list the daemon
/// would refuse.
///
/// # Errors
///
/// [`SymbolError::TooManySymbols`] or the first invalid record's error.
pub fn validate_records(symbols: &[SymbolRecord]) -> Result<(), SymbolError> {
    if symbols.len() > MAX_SYMBOLS_PER_FILE {
        return Err(SymbolError::TooManySymbols(symbols.len()));
    }
    for (index, symbol) in symbols.iter().enumerate() {
        validate_record(index, symbol)?;
    }
    Ok(())
}

fn validate_record(index: usize, symbol: &SymbolRecord) -> Result<(), SymbolError> {
    if let Err(reason) = validate_qualname(&symbol.qualname) {
        return Err(SymbolError::InvalidQualname { index, reason });
    }
    let scheme = symbol.hash.as_str().split_once(':').map(|(algo, _)| algo);
    if scheme != Some(SHA256_AST1_ALGO) {
        return Err(SymbolError::WrongHashScheme(index));
    }
    if symbol.lines.start == 0 || symbol.lines.end < symbol.lines.start {
        return Err(SymbolError::InvalidLines(index));
    }
    Ok(())
}

fn validate_qualname(qualname: &str) -> Result<(), &'static str> {
    if qualname.is_empty() {
        return Err("empty");
    }
    if qualname.len() > MAX_QUALNAME_BYTES {
        return Err("too long");
    }
    if qualname.chars().any(char::is_control) {
        return Err("control character");
    }
    if qualname.split(QUALNAME_SEPARATOR).any(str::is_empty) {
        return Err("empty segment");
    }
    Ok(())
}
