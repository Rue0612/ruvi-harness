//! Name handling for resolution (design §4, Graph): qualname segments, the
//! crate and module a file path implies, and reference paths reduced to the
//! segments a symbol's full name must end with.
//!
//! This is syntactic and approximate by design: `#[path]`, `cfg` and macros
//! are not followed. Precise names need rust-analyzer (design §3).

use std::collections::BTreeMap;

use super::symbol::QUALNAME_SEPARATOR;

/// Directories whose files form a crate's module tree: `src` for the library
/// and binaries, the others for their own test, bench and example crates.
pub const CRATE_SOURCE_DIRS: &[&str] = &["src", "tests", "benches", "examples"];
/// File stems that stand for their directory's module rather than a module
/// of their own.
pub const MODULE_ROOT_STEMS: &[&str] = &["lib", "main", "mod"];
/// Path keyword for the current crate.
pub const CRATE_KEYWORD: &str = "crate";
/// Path keywords dropped before matching (`self::x`, `super::x` and
/// `Self::x` are matched as `x`, preferring the nearest scope).
pub const SCOPE_KEYWORDS: &[&str] = &["self", "super", "Self"];
/// Separator of repository paths.
const PATH_SEPARATOR: &str = "/";
/// Extension of Rust sources.
const RUST_EXTENSION: &str = ".rs";
/// Opens a qualified self type segment (`<A as B>`).
const ANGLE_OPEN: char = '<';
/// Closes a qualified self type segment.
const ANGLE_CLOSE: char = '>';
/// Crate directory names use `-`; crate paths use `_`.
const CRATE_NAME_DASH: char = '-';
/// What [`CRATE_NAME_DASH`] becomes in a path.
const CRATE_NAME_UNDERSCORE: &str = "_";

/// The name each crate gives itself in its manifest, by the crate's directory
/// from the repository root (empty for a crate at the root).
pub type CrateNames = BTreeMap<String, String>;

/// Where a file sits: its crate's name (when its manifest or directory gives
/// one) and its module path inside that crate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilePlace {
    /// The crate name, from [`CrateNames`], else the directory that holds
    /// the source directory.
    pub crate_name: Option<String>,
    /// Module segments from the crate root to this file.
    pub module: Vec<String>,
}

impl FilePlace {
    /// The place `path` implies: `crates/foo-bar/src/a/mod.rs` is module
    /// `a` of crate `foo_bar`. A crate in `crates` goes by its own name
    /// instead, which a crate at the repository root has nowhere else.
    #[must_use]
    pub fn of(path: &str, crates: &CrateNames) -> Self {
        let parts: Vec<&str> = path.split(PATH_SEPARATOR).collect();
        let named = parts
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, part)| CRATE_SOURCE_DIRS.contains(part))
            .find_map(|(root, _)| {
                let name = crates.get(&parts[..root].join(PATH_SEPARATOR))?;
                Some((root, name))
            });
        if let Some((root, name)) = named {
            return Self {
                crate_name: Some(name.replace(CRATE_NAME_DASH, CRATE_NAME_UNDERSCORE)),
                module: module_segments(&parts[root + 1..]),
            };
        }
        let Some(root) = parts
            .iter()
            .rposition(|part| CRATE_SOURCE_DIRS.contains(part))
        else {
            return Self {
                crate_name: None,
                module: module_segments(&parts),
            };
        };
        let crate_name = root
            .checked_sub(1)
            .and_then(|dir| parts.get(dir))
            .map(|dir| dir.replace(CRATE_NAME_DASH, CRATE_NAME_UNDERSCORE));
        Self {
            crate_name,
            module: module_segments(&parts[root + 1..]),
        }
    }

    /// The full name of a symbol of this file: crate, module, qualname.
    #[must_use]
    pub fn full_name(&self, qualname: &str) -> Vec<String> {
        let mut name: Vec<String> = self.crate_name.iter().cloned().collect();
        name.extend(self.module.iter().cloned());
        name.extend(qualname_segments(qualname).map(str::to_owned));
        name
    }
}

/// The module segments of a file below its crate root.
fn module_segments(parts: &[&str]) -> Vec<String> {
    let Some((file, dirs)) = parts.split_last() else {
        return Vec::new();
    };
    let mut module: Vec<String> = dirs.iter().map(|dir| (*dir).to_owned()).collect();
    let stem = file.strip_suffix(RUST_EXTENSION).unwrap_or(file);
    if !MODULE_ROOT_STEMS.contains(&stem) {
        module.push(stem.to_owned());
    }
    module
}

/// The `::` segments of a qualname, keeping `<A::B as C>` whole.
pub fn qualname_segments(qualname: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0_usize;
    let mut start = 0;
    let mut segments = Vec::new();
    let bytes = qualname.as_bytes();
    let separator = QUALNAME_SEPARATOR.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match char::from(bytes[index]) {
            ANGLE_OPEN => depth += 1,
            ANGLE_CLOSE => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 && bytes[index..].starts_with(separator) {
            segments.push(&qualname[start..index]);
            index += separator.len();
            start = index;
            continue;
        }
        index += 1;
    }
    if !qualname.is_empty() {
        segments.push(&qualname[start..]);
    }
    segments.into_iter()
}

/// The segments a reference path must match: `crate` becomes the crate's
/// name (or is dropped when it has none) and scope keywords are dropped.
#[must_use]
pub fn path_key(path: &[String], own_crate: Option<&str>) -> Vec<String> {
    let mut key = Vec::with_capacity(path.len());
    for (index, segment) in path.iter().enumerate() {
        if index == 0 && segment == CRATE_KEYWORD {
            key.extend(own_crate.map(str::to_owned));
        } else if !SCOPE_KEYWORDS.contains(&segment.as_str()) {
            key.push(segment.clone());
        }
    }
    key
}

/// Writes the normalized segments of `path` into `out` without cloning strings.
pub(crate) fn path_key_into<'a>(
    path: &'a [String],
    own_crate: Option<&'a str>,
    out: &mut Vec<&'a str>,
) {
    out.clear();
    for (index, segment) in path.iter().enumerate() {
        if index == 0 && segment == CRATE_KEYWORD {
            if let Some(crate_name) = own_crate {
                out.push(crate_name);
            }
        } else if !SCOPE_KEYWORDS.contains(&segment.as_str()) {
            out.push(segment.as_str());
        }
    }
}

/// Whether a full name ends with `key` (a non-empty key).
#[must_use]
pub fn ends_with(full_name: &[String], key: &[String]) -> bool {
    !key.is_empty() && full_name.ends_with(key)
}

/// Whether a symbol with `qualname` sits in `scope` (the empty scope is the
/// whole file).
#[must_use]
pub fn in_scope(qualname: &str, scope: &str) -> bool {
    scope.is_empty()
        || qualname == scope
        || qualname
            .strip_prefix(scope)
            .is_some_and(|rest| rest.starts_with(QUALNAME_SEPARATOR))
}

/// How many leading qualname segments two symbols share.
#[must_use]
pub fn shared_scope(left: &str, right: &str) -> usize {
    qualname_segments(left)
        .zip(qualname_segments(right))
        .take_while(|(a, b)| a == b)
        .count()
}
