//! Symbols that only changed place (`docs/reviewer-design.md` §2), looked up
//! from either end. A move is not a change, so it gets no test signal.

use std::collections::BTreeMap;

use collective::cartography::arch_diff::{SymbolDiff, SymbolKey};

/// The moves of one turn.
pub struct Moves<'a> {
    from: &'a BTreeMap<SymbolKey, SymbolKey>,
    to: BTreeMap<&'a SymbolKey, &'a SymbolKey>,
}

impl<'a> Moves<'a> {
    /// The moves `diff` found.
    #[must_use]
    pub fn new(diff: &'a SymbolDiff) -> Self {
        Self {
            from: &diff.moved_symbols,
            to: diff
                .moved_symbols
                .iter()
                .map(|(new, old)| (old, new))
                .collect(),
        }
    }

    /// Where the added symbol `new` was before.
    #[must_use]
    pub fn from(&self, new: &SymbolKey) -> Option<&SymbolKey> {
        self.from.get(new)
    }

    /// Where the removed symbol `old` is now.
    #[must_use]
    pub fn to(&self, old: &SymbolKey) -> Option<&SymbolKey> {
        self.to.get(old).copied()
    }
}
