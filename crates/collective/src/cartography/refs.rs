//! What each symbol of a file names, as the parser helper reports it
//! (`docs/cartography-design.md` §4, Graph and blast radius).
//!
//! These are **raw, unresolved** references: path segments as written in
//! the source. Resolving them by name (in-file scope, then `use` imports,
//! then a unique match across the crate) happens later, from the cached
//! per-blob lists of a whole tree. `contains` edges follow from the
//! qualnames alone, so they are not reported here.
//!
//! The lists come from hostile source code, so [`validate_refs`] caps and
//! checks them before anything else uses them; a file that breaks a rule is
//! refused whole, like its symbols.

use serde::{Deserialize, Serialize};

use super::written::{MAX_WRITTEN_PER_FILE, Receiver, Written};

/// Most references accepted for one file.
pub const MAX_REFS_PER_FILE: usize = 65_536;
/// Most `use` imports accepted for one file.
pub const MAX_IMPORTS_PER_FILE: usize = 4_096;
/// Most segments in one referenced or imported path.
pub const MAX_PATH_SEGMENTS: usize = 32;
/// Longest accepted path segment, in bytes.
pub const MAX_SEGMENT_BYTES: usize = 256;
/// Longest accepted import scope (a module qualname), in bytes.
pub const MAX_SCOPE_BYTES: usize = crate::cartography::symbol::MAX_QUALNAME_BYTES;

/// Built-in type names. A one-segment type reference to one of these names
/// nothing in the repository, so the helper leaves it out.
pub const PRIMITIVE_TYPES: &[&str] = &[
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64",
    "i128", "isize", "f16", "f32", "f64", "f128",
];

/// How a symbol names another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    /// A call: `path(…)`, or `.name(…)` with the method name as the path.
    Calls,
    /// A type, constant or other path named in a signature, field, body,
    /// pattern or struct literal without being called.
    ReferencesType,
    /// The trait of an `impl Trait for Type` block.
    Implements,
}

/// One name a symbol uses.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SymbolRef {
    /// Index of the referring symbol in the file's symbol list.
    pub from: u32,
    /// How it is named.
    pub kind: RefKind,
    /// The path as written, generics dropped (`["Vec", "new"]`).
    pub path: Vec<String>,
    /// What it is called on, for `.name(…)` and for `Type::name(…)`. None for
    /// a name that is no method.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Receiver>,
}

impl SymbolRef {
    /// Whether this is a call as `value.name(…)`.
    #[must_use]
    pub fn is_method_call(&self) -> bool {
        self.on.is_some() && self.path.len() == 1
    }
}

/// One name a `use` item brings into a module of the file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Import {
    /// The module it applies to: an inline `mod`'s qualname, or empty for the
    /// file's top level.
    pub scope: String,
    /// The local name; empty for a glob import.
    pub alias: String,
    /// The imported path (for a glob, the module whose names come in).
    pub path: Vec<String>,
}

impl Import {
    /// Whether this is a glob import (`use a::b::*`).
    #[must_use]
    pub fn is_glob(&self) -> bool {
        self.alias.is_empty()
    }
}

/// The references and imports of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRefs {
    /// What each symbol names, sorted and without duplicates.
    pub refs: Vec<SymbolRef>,
    /// The file's `use` imports.
    pub imports: Vec<Import>,
    /// The types written for its symbols and their fields.
    #[serde(default)]
    pub written: Vec<Written>,
}

/// Why a file's references were refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RefsError {
    /// More references or imports than the caps allow.
    #[error("too many references or imports in one file")]
    TooMany,
    /// A reference points at a symbol the file does not have.
    #[error("a reference names a symbol index past the file's symbols")]
    UnknownSymbol,
    /// A path is empty, too long, or has an empty or oversized segment.
    #[error("a referenced or imported path breaks the path rules")]
    BadPath,
    /// A written type or what a method is called on breaks the rules.
    #[error("a written type breaks the type rules")]
    BadType,
    /// An import scope is too long.
    #[error("an import scope is too long")]
    BadScope,
}

/// Checks `refs` of a file with `symbol_count` symbols against the caps and
/// record rules.
///
/// # Errors
///
/// The first broken rule, as a [`RefsError`].
pub fn validate_refs(refs: &FileRefs, symbol_count: usize) -> Result<(), RefsError> {
    if refs.refs.len() > MAX_REFS_PER_FILE
        || refs.imports.len() > MAX_IMPORTS_PER_FILE
        || refs.written.len() > MAX_WRITTEN_PER_FILE
    {
        return Err(RefsError::TooMany);
    }
    let known = |symbol: u32| usize::try_from(symbol).is_ok_and(|at| at < symbol_count);
    for reference in &refs.refs {
        if !known(reference.from) {
            return Err(RefsError::UnknownSymbol);
        }
        check_path(&reference.path)?;
        if !reference.on.as_ref().is_none_or(Receiver::fits) {
            return Err(RefsError::BadType);
        }
    }
    for written in &refs.written {
        if !known(written.of) {
            return Err(RefsError::UnknownSymbol);
        }
        if !written.fits() {
            return Err(RefsError::BadType);
        }
    }
    for import in &refs.imports {
        if import.scope.len() > MAX_SCOPE_BYTES {
            return Err(RefsError::BadScope);
        }
        if import.alias.len() > MAX_SEGMENT_BYTES {
            return Err(RefsError::BadPath);
        }
        check_path(&import.path)?;
    }
    Ok(())
}

fn check_path(path: &[String]) -> Result<(), RefsError> {
    let fits = !path.is_empty()
        && path.len() <= MAX_PATH_SEGMENTS
        && path
            .iter()
            .all(|segment| !segment.is_empty() && segment.len() <= MAX_SEGMENT_BYTES);
    if fits {
        Ok(())
    } else {
        Err(RefsError::BadPath)
    }
}
