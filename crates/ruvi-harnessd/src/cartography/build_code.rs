//! Which files cargo runs while it builds: procedural macros and build
//! scripts with another name than `build.rs`, from the manifests. Ruvi looks
//! for the same files before a review is applied, so both follow one rule.
//!
//! As in [`super::manifest`], no TOML parser: a line in an unusual form can
//! be missed, but the manifest that holds it is itself a marked risk.

use std::collections::{BTreeMap, BTreeSet};

use super::manifest::MAX_MANIFEST_BYTES;

/// What makes a crate a procedural macro, without spaces and quotes.
const MACRO_KEYS: &[&str] = &["proc-macro=true", "proc_macro=true"];
/// The crate type that does the same.
const MACRO_TYPE: &str = "proc-macro";
/// Keys that list crate types, or hold them in a table.
const TYPE_KEYS: &[&str] = &[
    "crate-type",
    "crate_type",
    "lib.crate-type",
    "lib.crate_type",
    LIB_KEY,
];
/// Keys that name the build script, or hold its name in a table.
const BUILD_KEYS: &[&str] = &["build", "package.build", "package"];
/// Keys that name the library's file, or hold its name in a table.
const LIB_FILE_KEYS: &[&str] = &["lib.path", LIB_KEY];
/// The library's table, and the key in it that names its file.
const LIB_KEY: &str = "lib";
const PATH_KEY: &str = "path";
/// Quotes a TOML string may use on one line.
const QUOTES: &[char] = &['"', '\''];
/// Starts a comment.
const COMMENT: char = '#';

/// The files of one tree that cargo runs while it builds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildCode {
    /// By crate directory, whether it is a procedural macro.
    crates: BTreeMap<String, bool>,
    /// Files the manifests name: build scripts, and those of procedural
    /// macros.
    named: BTreeSet<String>,
}

impl BuildCode {
    /// Reads the manifest of the crate in `dir` (`""` is the root).
    pub(super) fn add(&mut self, dir: &str, manifest: &[u8]) {
        let text = if manifest.len() > MAX_MANIFEST_BYTES {
            ""
        } else {
            std::str::from_utf8(manifest).unwrap_or_default()
        };
        let found = Found::in_manifest(text);
        let lib_files = found.lib_files.iter().filter(|_| found.is_macro);
        let named = found.scripts.iter().chain(lib_files);
        self.named
            .extend(named.filter_map(|file| joined(dir, file)));
        self.crates.insert(dir.to_owned(), found.is_macro);
    }

    /// Whether cargo runs `path`: a file that a manifest names for
    /// that, or a source of a procedural macro's crate.
    #[must_use]
    pub fn contains(&self, path: &str) -> bool {
        if self.named.contains(path) {
            return true;
        }
        let mut dir = path;
        while !dir.is_empty() {
            dir = dir.rsplit_once('/').map_or("", |(parent, _)| parent);
            if let Some(is_macro) = self.crates.get(dir) {
                return *is_macro;
            }
        }
        false
    }
}

/// What one manifest says of its build.
#[derive(Default)]
struct Found {
    is_macro: bool,
    scripts: Vec<String>,
    /// The library's file, when it says which.
    lib_files: Vec<String>,
}

impl Found {
    fn in_manifest(text: &str) -> Self {
        let mut found = Self::default();
        let mut in_lib = false;
        // The key whose value goes on, and how many brackets it has open.
        let mut open: Option<(String, usize)> = None;
        for line in text.lines().map(str::trim) {
            let code = Code::of(line);
            if open.is_none() && line.starts_with('[') {
                in_lib = code.bare.trim_matches(['[', ']']) == LIB_KEY;
                continue;
            }
            found.is_macro |= MACRO_KEYS.iter().any(|key| code.bare.contains(key));
            let key = code.bare.split_once('=').map(|(key, _)| key);
            let key = match key {
                Some(PATH_KEY) if in_lib => Some("lib.path"),
                key => key.filter(|key| is_known(key)),
            };
            // A known key starts anew, also where a text only looks like a
            // list that never ends.
            let (key, before) = match (key, open.take()) {
                (Some(key), _) => (key.to_owned(), 0),
                (None, Some(goes_on)) => goes_on,
                (None, None) => continue,
            };
            found.take(&key, code.strings);
            let depth = (before + code.opens).saturating_sub(code.closes);
            open = (depth > 0).then_some((key, depth));
        }
        found
    }

    /// Takes the texts in the value of `key`.
    fn take(&mut self, key: &str, texts: Vec<String>) {
        self.is_macro |= TYPE_KEYS.contains(&key) && texts.iter().any(|text| text == MACRO_TYPE);
        if BUILD_KEYS.contains(&key) {
            self.scripts.extend(texts);
        } else if LIB_FILE_KEYS.contains(&key) {
            self.lib_files.extend(texts);
        }
    }
}

fn is_known(key: &str) -> bool {
    [TYPE_KEYS, BUILD_KEYS, LIB_FILE_KEYS]
        .iter()
        .any(|keys| keys.contains(&key))
}

/// One line of a manifest, without its comment.
#[derive(Default)]
struct Code {
    /// Without spaces and quotes.
    bare: String,
    /// The texts between quotes.
    strings: Vec<String>,
    /// How many lists and tables it opens, and how many it closes.
    opens: usize,
    closes: usize,
}

impl Code {
    fn of(line: &str) -> Self {
        let mut code = Self::default();
        let mut inside: Option<(char, String)> = None;
        for c in line.chars() {
            if !c.is_whitespace() && !QUOTES.contains(&c) && (inside.is_some() || c != COMMENT) {
                code.bare.push(c);
            }
            match (&mut inside, c) {
                (Some((quote, text)), c) if c == *quote => {
                    code.strings.push(std::mem::take(text));
                    inside = None;
                }
                (Some((_, text)), c) => text.push(c),
                (None, c) if QUOTES.contains(&c) => inside = Some((c, String::new())),
                (None, COMMENT) => break,
                (None, '[' | '{') => code.opens += 1,
                (None, ']' | '}') => code.closes += 1,
                (None, _) => {}
            }
        }
        code
    }
}

/// `script` from `dir`, without `.` and `..`; `None` outside the tree.
fn joined(dir: &str, script: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in script.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
#[path = "build_code_tests.rs"]
mod tests;
