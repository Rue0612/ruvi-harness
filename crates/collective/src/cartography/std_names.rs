//! Names that the standard library's methods have too.
//!
//! The index has names and no types, so nothing tells whose method
//! `items.len()` calls. When the standard library has one of that name, it
//! is more often the one meant than a function of the tree (design §4).

use std::collections::HashSet;
use std::sync::LazyLock;

/// Methods of `core`, `alloc` and `std`, one a line, sorted. A name that is
/// missing only makes a link look more certain than it is, so the list need
/// not follow every release.
pub(super) const METHODS: &str = include_str!("std_methods.txt");

static LOOKUP: LazyLock<HashSet<&str>> = LazyLock::new(|| METHODS.lines().collect());

/// Whether a type of the standard library has a method named `name`.
pub(super) fn is_std_method(name: &str) -> bool {
    LOOKUP.contains(name)
}
