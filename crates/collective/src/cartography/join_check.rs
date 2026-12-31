//! Pure AST symbol-check verification for 3-way file joins
//! (`docs/collective-design.md` §8).
//!
//! After a confined 3-way line merge (`git merge-file`) exits cleanly on a Rust
//! file, this module compares the `sha256-ast1` hashes of every symbol across
//! `(base, current, other, joined)` and decides whether the join is clean,
//! valid with dual-edited symbols marked, or must be held for the user.
//!
//! Pure data and functions only: no I/O, no git, no parser (`AGENTS.md` rule 4).
//! Because `sha256-ast1` ignores comments and whitespace, comment-only edits
//! follow Git's line merge alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use super::arch_diff::SymbolKey;
use super::symbol::{FileSymbols, SymbolKind};
use crate::memory::anchor::TaggedHash;

/// Which of the four inputs to a 3-way symbol check caused a hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinSide {
    /// Common ancestor before either side edited the file.
    Base,
    /// Current text (for example the accepted line or open buffer).
    Current,
    /// Incoming text (for example an agent's worktree).
    Other,
    /// Result of the 3-way line merge.
    Joined,
}

impl JoinSide {
    /// Stable lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Current => "current",
            Self::Other => "other",
            Self::Joined => "joined",
        }
    }
}

impl fmt::Display for JoinSide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A symbol edited on both sides whose 3-way line merge succeeded cleanly.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MarkedSymbol {
    /// File-local qualified name of the symbol.
    pub qualname: String,
    /// Harness symbol kind.
    pub kind: SymbolKind,
}

impl MarkedSymbol {
    /// Its identity, as a symbol of the file `path`.
    #[must_use]
    pub fn key(&self, path: &str) -> SymbolKey {
        SymbolKey {
            path: path.to_owned(),
            qualname: self.qualname.clone(),
            kind: self.kind,
        }
    }
}

/// Why the AST symbol check refused a 3-way line merge (fail closed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SymbolHoldReason {
    /// One of `base`, `current`, `other`, or `joined` failed to parse or was
    /// skipped by the indexer.
    ParseFailed {
        /// Which side failed to parse.
        side: JoinSide,
    },
    /// A file contains duplicate `(qualname, kind)` symbols (for example `cfg`
    /// variants) that cannot be uniquely anchored.
    AmbiguousSymbol {
        /// Which side holds the duplicate identity.
        side: JoinSide,
        /// Duplicate qualified name.
        qualname: String,
        /// Duplicate symbol kind.
        kind: SymbolKind,
    },
    /// Joined symbol AST hash does not match the sole side that changed (or
    /// kept) it.
    HashMismatch {
        /// Qualified name of the mismatched symbol.
        qualname: String,
        /// Kind of the mismatched symbol.
        kind: SymbolKind,
    },
    /// One side modified a symbol while the other deleted it.
    DeleteModifyConflict {
        /// Qualified name of the conflicting symbol.
        qualname: String,
        /// Kind of the conflicting symbol.
        kind: SymbolKind,
    },
}

/// Outcome of verifying a 3-way line merge against the `sha256-ast1` hashes of
/// all four sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SymbolCheckOutcome {
    /// Every symbol matches the side that kept or changed it, and no symbol was
    /// edited on both sides.
    Clean,
    /// The join is valid, and every listed symbol was edited on both sides
    /// (sorted deterministically by `(qualname, kind)`).
    Marked {
        /// Symbols changed on both `current` and `other`.
        both_sides: Vec<MarkedSymbol>,
    },
    /// Verification failed closed; the file must be held for manual merge.
    Hold(SymbolHoldReason),
}

/// Verifies the four sides of a 3-way join when any side may have failed to
/// parse (represented by `None`).
///
/// Fails closed with [`SymbolHoldReason::ParseFailed`] if any side is `None`
/// (checked in order `Base`, `Current`, `Other`, `Joined`), then delegates to
/// [`check_joined_symbols`].
#[must_use]
pub fn check_parsed_symbols(
    base: Option<&FileSymbols>,
    current: Option<&FileSymbols>,
    other: Option<&FileSymbols>,
    joined: Option<&FileSymbols>,
) -> SymbolCheckOutcome {
    let Some(base) = base else {
        return SymbolCheckOutcome::Hold(SymbolHoldReason::ParseFailed {
            side: JoinSide::Base,
        });
    };
    let Some(current) = current else {
        return SymbolCheckOutcome::Hold(SymbolHoldReason::ParseFailed {
            side: JoinSide::Current,
        });
    };
    let Some(other) = other else {
        return SymbolCheckOutcome::Hold(SymbolHoldReason::ParseFailed {
            side: JoinSide::Other,
        });
    };
    let Some(joined) = joined else {
        return SymbolCheckOutcome::Hold(SymbolHoldReason::ParseFailed {
            side: JoinSide::Joined,
        });
    };
    check_joined_symbols(base, current, other, joined)
}

/// Verifies a 3-way line merge using the parsed [`FileSymbols`] of all four
/// sides.
///
/// Fails closed if any side contains duplicate `(qualname, kind)` identities,
/// if any unchanged or single-side-edited symbol has a different `sha256-ast1`
/// hash in `joined`, or if one side modified a symbol that the other deleted.
/// Symbols edited on both sides (including enclosing `impl`/`trait`/`mod`
/// blocks when both sides edited members inside them) are allowed when present
/// in `joined` and reported in deterministic order under
/// [`SymbolCheckOutcome::Marked`].
#[must_use]
pub fn check_joined_symbols(
    base: &FileSymbols,
    current: &FileSymbols,
    other: &FileSymbols,
    joined: &FileSymbols,
) -> SymbolCheckOutcome {
    let base_map = match index_unique(JoinSide::Base, base) {
        Ok(map) => map,
        Err(reason) => return SymbolCheckOutcome::Hold(reason),
    };
    let current_map = match index_unique(JoinSide::Current, current) {
        Ok(map) => map,
        Err(reason) => return SymbolCheckOutcome::Hold(reason),
    };
    let other_map = match index_unique(JoinSide::Other, other) {
        Ok(map) => map,
        Err(reason) => return SymbolCheckOutcome::Hold(reason),
    };
    let joined_map = match index_unique(JoinSide::Joined, joined) {
        Ok(map) => map,
        Err(reason) => return SymbolCheckOutcome::Hold(reason),
    };

    let mut keys: BTreeSet<(&str, SymbolKind)> = BTreeSet::new();
    keys.extend(base_map.keys().copied());
    keys.extend(current_map.keys().copied());
    keys.extend(other_map.keys().copied());
    keys.extend(joined_map.keys().copied());

    let mut both_sides = Vec::new();
    for key in keys {
        let (qualname, kind) = key;
        let b = base_map.get(&key).copied();
        let c = current_map.get(&key).copied();
        let o = other_map.get(&key).copied();
        let j = joined_map.get(&key).copied();
        match verify_symbol(qualname, kind, b, c, o, j) {
            Ok(Some(marked)) => both_sides.push(marked),
            Ok(None) => {}
            Err(reason) => return SymbolCheckOutcome::Hold(reason),
        }
    }

    if both_sides.is_empty() {
        SymbolCheckOutcome::Clean
    } else {
        SymbolCheckOutcome::Marked { both_sides }
    }
}

/// Maps each unique `(qualname, kind)` in `file` to its `ast1` hash, refusing
/// the first duplicate in source order.
fn index_unique(
    side: JoinSide,
    file: &FileSymbols,
) -> Result<BTreeMap<(&str, SymbolKind), &TaggedHash>, SymbolHoldReason> {
    let mut map = BTreeMap::new();
    for symbol in file.symbols() {
        let key = (symbol.qualname.as_str(), symbol.kind);
        if map.insert(key, &symbol.hash).is_some() {
            return Err(SymbolHoldReason::AmbiguousSymbol {
                side,
                qualname: symbol.qualname.clone(),
                kind: symbol.kind,
            });
        }
    }
    Ok(map)
}

/// Verifies one `(qualname, kind)` across `(base, current, other, joined)`.
fn verify_symbol(
    qualname: &str,
    kind: SymbolKind,
    base: Option<&TaggedHash>,
    current: Option<&TaggedHash>,
    other: Option<&TaggedHash>,
    joined: Option<&TaggedHash>,
) -> Result<Option<MarkedSymbol>, SymbolHoldReason> {
    let mismatch = || SymbolHoldReason::HashMismatch {
        qualname: qualname.to_owned(),
        kind,
    };

    if current == base && other == base {
        return if joined == base {
            Ok(None)
        } else {
            Err(mismatch())
        };
    }
    if other == base {
        return if joined == current {
            Ok(None)
        } else {
            Err(mismatch())
        };
    }
    if current == base {
        return if joined == other {
            Ok(None)
        } else {
            Err(mismatch())
        };
    }

    // Both sides differ from base.
    match (current, other) {
        (None, None) => {
            if joined.is_none() {
                Ok(None)
            } else {
                Err(mismatch())
            }
        }
        (None, Some(_)) | (Some(_), None) => Err(SymbolHoldReason::DeleteModifyConflict {
            qualname: qualname.to_owned(),
            kind,
        }),
        (Some(cur), Some(oth)) => {
            if joined.is_none() || (cur == oth && joined != Some(cur)) {
                return Err(mismatch());
            }
            Ok(Some(MarkedSymbol {
                qualname: qualname.to_owned(),
                kind,
            }))
        }
    }
}
