//! The name a crate gives itself, from its `Cargo.toml`.
//!
//! The manifest is hostile input, so this is no TOML parser: it reads lines,
//! never nests, and accepts only the plain form that `cargo new` writes. A
//! manifest in another form gives no name, and the crate goes by its
//! directory's.

/// File name of a crate's manifest.
pub const MANIFEST_NAME: &str = "Cargo.toml";
/// Largest manifest read, in bytes.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Most manifests read in one tree.
pub const MAX_MANIFESTS: usize = 1024;
/// Longest crate name accepted (crates.io's own limit).
const MAX_NAME_BYTES: usize = 64;
/// Section of the package, whose name the library takes by default.
const PACKAGE_SECTION: &str = "[package]";
/// Section that may give the library another name.
const LIB_SECTION: &str = "[lib]";
/// The key that holds a name.
const NAME_KEY: &str = "name";
/// Quotes a TOML string may use on one line.
const QUOTES: &[char] = &['"', '\''];

/// The name other crates write in `use`: `[lib]`'s, else `[package]`'s.
#[must_use]
pub fn crate_name(manifest: &[u8]) -> Option<String> {
    if manifest.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let text = std::str::from_utf8(manifest).ok()?;
    let mut section = "";
    let mut package = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
            continue;
        }
        match section {
            LIB_SECTION => {
                if let Some(name) = name_value(line) {
                    return Some(name.to_owned());
                }
            }
            PACKAGE_SECTION => package = package.or_else(|| name_value(line)),
            _ => {}
        }
    }
    package.map(str::to_owned)
}

/// The value of a `name = "value"` line.
fn name_value(line: &str) -> Option<&str> {
    let value = line.strip_prefix(NAME_KEY)?.trim_start();
    let value = value.strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| QUOTES.contains(c))?;
    let (name, _) = value[quote.len_utf8()..].split_once(quote)?;
    let valid = !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    valid.then_some(name)
}

#[cfg(test)]
#[path = "manifest_tests.rs"]
mod tests;
