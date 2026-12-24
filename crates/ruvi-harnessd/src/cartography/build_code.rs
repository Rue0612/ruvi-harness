//! Which files cargo runs while it builds: procedural macros and build
//! scripts with another name than `build.rs`, from the manifests.
//!
//! As in [`super::manifest`], no TOML parser: a line in an unusual form can
//! be missed, but the manifest that holds it is itself a marked risk.

use std::collections::{BTreeMap, BTreeSet};

use super::manifest::MAX_MANIFEST_BYTES;

/// Keys that make a crate a procedural macro, without spaces.
const MACRO_KEYS: &[&str] = &["proc-macro=true", "proc_macro=true"];
/// Keys that name the build script.
const BUILD_KEYS: &[&str] = &["build", "package.build"];
/// Quotes a TOML string may use on one line.
const QUOTES: &[char] = &['"', '\''];
/// Starts a comment.
const COMMENT: char = '#';

/// The files of one tree that cargo runs while it builds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildCode {
    /// By crate directory, whether it is a procedural macro.
    crates: BTreeMap<String, bool>,
    /// Build scripts the manifests name.
    scripts: BTreeSet<String>,
}

impl BuildCode {
    /// Reads the manifest of the crate in `dir` (`""` is the root).
    pub(super) fn add(&mut self, dir: &str, manifest: &[u8]) {
        let text = if manifest.len() > MAX_MANIFEST_BYTES {
            ""
        } else {
            std::str::from_utf8(manifest).unwrap_or_default()
        };
        let mut is_macro = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with(COMMENT) {
                continue;
            }
            let packed: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            is_macro |= MACRO_KEYS.iter().any(|key| packed.contains(key));
            if let Some((key, value)) = line.split_once('=')
                && BUILD_KEYS.contains(&key.trim())
            {
                // Every other piece is inside quotes.
                let named = value.split(QUOTES).skip(1).step_by(2);
                self.scripts
                    .extend(named.filter_map(|script| joined(dir, script)));
            }
        }
        self.crates.insert(dir.to_owned(), is_macro);
    }

    /// Whether cargo runs `path`: a named build script, or a source of a
    /// procedural macro's crate.
    #[must_use]
    pub fn contains(&self, path: &str) -> bool {
        if self.scripts.contains(path) {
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
