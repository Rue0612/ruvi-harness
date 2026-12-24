//! Broken bodies for mutation testing (`docs/reviewer-design.md` §3), as the
//! parser helper suggests them (`ruvi-harness-indexer --stubs`).
//!
//! The helper reads hostile source, so it never sends text: a body is one of
//! the fixed [`Stub`]s, and a byte range that [`validate_stubs`] checks
//! against the blob the daemon sent.

use serde::{Deserialize, Serialize};

use super::symbol::{MAX_QUALNAME_BYTES, MAX_SYMBOLS_PER_FILE, SymbolKind};

/// A fixed replacement body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stub {
    /// `()`
    Unit,
    /// `true`
    True,
    /// `false`
    False,
    /// `0`
    Zero,
    /// `1`
    One,
    /// `0.0`
    ZeroFloat,
    /// `""`
    EmptyStr,
    /// `None`
    NoneValue,
    /// `Ok(())`
    OkUnit,
    /// `Ok(Default::default())`
    OkDefault,
    /// `Default::default()`
    Default,
}

impl Stub {
    /// The expression the body answers with.
    #[must_use]
    pub const fn expression(self) -> &'static str {
        match self {
            Self::Unit => "()",
            Self::True => "true",
            Self::False => "false",
            Self::Zero => "0",
            Self::One => "1",
            Self::ZeroFloat => "0.0",
            Self::EmptyStr => "\"\"",
            Self::NoneValue => "None",
            Self::OkUnit => "Ok(())",
            Self::OkDefault => "Ok(Default::default())",
            Self::Default => "Default::default()",
        }
    }

    /// The whole broken body. It allows `unused`, so a repository that
    /// denies warnings still builds it with its arguments unread.
    #[must_use]
    pub fn body(self) -> String {
        format!("{{\n#![allow(unused)]\n{}\n}}", self.expression())
    }
}

/// One function that can be broken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FnStubs {
    /// The function's symbol name, as in its symbol record.
    pub qualname: String,
    /// [`SymbolKind::Fn`] or [`SymbolKind::Method`].
    pub kind: SymbolKind,
    /// Byte offset of the body's `{` in the blob.
    pub start: u32,
    /// Byte offset just past the body's `}`.
    pub end: u32,
    /// The bodies to try.
    pub stubs: Vec<Stub>,
}

/// The helper's answer for one blob. A file it cannot parse yields nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StubsResult {
    /// The functions that can be broken, in source order.
    pub functions: Vec<FnStubs>,
}

/// Most bodies tried for one function.
pub const MAX_STUBS_PER_FN: usize = 2;

/// Keeps the entries that fit `blob`: a function, a braced range inside the
/// blob and a few bodies. Anything else is dropped (fail closed).
#[must_use]
pub fn validate_stubs(result: StubsResult, blob: &str) -> Vec<FnStubs> {
    let fits = |f: &FnStubs| {
        let range = usize::try_from(f.start)
            .ok()
            .zip(usize::try_from(f.end).ok())
            .and_then(|(start, end)| blob.get(start..end));
        matches!(f.kind, SymbolKind::Fn | SymbolKind::Method)
            && f.qualname.len() <= MAX_QUALNAME_BYTES
            && (1..=MAX_STUBS_PER_FN).contains(&f.stubs.len())
            && range.is_some_and(|body| body.starts_with('{') && body.ends_with('}'))
    };
    result
        .functions
        .into_iter()
        .filter(fits)
        .take(MAX_SYMBOLS_PER_FILE)
        .collect()
}

#[cfg(test)]
#[path = "stubs_tests.rs"]
mod tests;
