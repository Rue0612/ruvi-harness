//! A place in the code, as a plan names it: `src/a.rs` for a whole file, or
//! `src/a.rs::Store::save` for one symbol and what is inside it.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::cartography::names::in_scope;
use crate::cartography::symbol::QUALNAME_SEPARATOR;

/// Longest name of a place, in bytes.
pub const MAX_ITEM_BYTES: usize = 300;
/// Separator of repository paths.
const PATH_SEPARATOR: char = '/';
/// Extension of the only language that has symbols today.
const RUST_EXTENSION: &str = ".rs";
/// Characters of a path besides letters and digits.
const PATH_CHARS: &str = "_-./";
/// Characters of a symbol besides letters and digits: `<A<T> as B>::run`.
const SYMBOL_CHARS: &str = "_:<>, &'[]();*";

/// A file, or a symbol of a file.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Item {
    path: String,
    symbol: String,
}

/// Why a text does not name a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ItemError {
    /// Over [`MAX_ITEM_BYTES`].
    #[error("a place in the code is longer than {MAX_ITEM_BYTES} bytes")]
    TooLong,
    /// A path that leaves the project, has two spellings or odd characters.
    #[error(
        "a path must start at the project's root and have only ASCII letters, digits and `{PATH_CHARS}`"
    )]
    Path,
    /// A symbol with odd characters or an empty part.
    #[error("a symbol must be written like `Store::save`, in ASCII")]
    Symbol,
    /// A symbol in a file that is not Rust.
    #[error("only a Rust file has symbols: name the whole file")]
    NotRust,
}

impl Item {
    /// Reads `path` or `path::symbol`. Each place has one spelling, so two
    /// pieces cannot own the same code under two names.
    ///
    /// # Errors
    ///
    /// [`ItemError`] when it is not one.
    pub fn parse(text: &str) -> Result<Self, ItemError> {
        if text.len() > MAX_ITEM_BYTES {
            return Err(ItemError::TooLong);
        }
        let (path, symbol) = match text.split_once(QUALNAME_SEPARATOR) {
            Some((path, symbol)) => (path, Some(symbol)),
            None => (text, None),
        };
        if !is_path(path) {
            return Err(ItemError::Path);
        }
        if symbol.is_some_and(|symbol| !is_symbol(symbol)) {
            return Err(ItemError::Symbol);
        }
        let symbol = symbol.unwrap_or_default();
        let item = Self {
            path: path.to_owned(),
            symbol: symbol.to_owned(),
        };
        if item.symbol().is_some() && !item.is_rust() {
            return Err(ItemError::NotRust);
        }
        Ok(item)
    }

    /// Whether the file is Rust.
    #[must_use]
    pub fn is_rust(&self) -> bool {
        self.path.ends_with(RUST_EXTENSION)
    }

    /// The file, from the project's root.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The symbol in the file, or `None` for the whole file.
    #[must_use]
    pub fn symbol(&self) -> Option<&str> {
        (!self.symbol.is_empty()).then_some(self.symbol.as_str())
    }

    /// Whether `other` is this place or inside it.
    #[must_use]
    pub fn contains(&self, other: &Self) -> bool {
        self.path == other.path && in_scope(&other.symbol, &self.symbol)
    }

    /// Whether some code is in both.
    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        self.contains(other) || other.contains(self)
    }
}

fn is_path(path: &str) -> bool {
    path.chars()
        .all(|c| c.is_ascii_alphanumeric() || PATH_CHARS.contains(c))
        && path
            .split(PATH_SEPARATOR)
            .all(|part| !matches!(part, "" | "." | ".."))
}

fn is_symbol(symbol: &str) -> bool {
    symbol
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || SYMBOL_CHARS.contains(c))
        && symbol
            .split(QUALNAME_SEPARATOR)
            .all(|part| !part.is_empty() && part.trim() == part)
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.path)?;
        if let Some(symbol) = self.symbol() {
            write!(f, "{QUALNAME_SEPARATOR}{symbol}")?;
        }
        Ok(())
    }
}

impl TryFrom<String> for Item {
    type Error = ItemError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<Item> for String {
    fn from(item: Item) -> Self {
        item.to_string()
    }
}
