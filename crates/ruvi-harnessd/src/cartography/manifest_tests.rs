//! Tests for reading a crate's name.

use super::*;

fn name(text: &str) -> Option<String> {
    crate_name(text.as_bytes())
}

#[test]
fn reads_the_name_the_library_goes_by() {
    // Verifies the package's name is used unless `[lib]` gives another, and
    // that names in other sections (a binary, a dependency) are not taken.
    let package = "[package]\nname = \"my-calc\" # why\nversion = \"1\"\n";
    assert_eq!(name(package).as_deref(), Some("my-calc"));
    let lib = format!("{package}\n[lib]\npath = 'x.rs'\nname = 'calc'\n");
    assert_eq!(name(&lib).as_deref(), Some("calc"));
    let bin = format!("[[bin]]\nname = \"tool\"\n{package}[dependencies.x]\nname = \"y\"\n");
    assert_eq!(name(&bin).as_deref(), Some("my-calc"));
    assert_eq!(name("[workspace]\nmembers = [\"a\"]\n"), None);
}

#[test]
fn refuses_what_is_not_a_plain_crate_name() {
    // Verifies hostile manifests give no name: other characters, an open
    // string, a longer key, too long a name, bytes that are not UTF-8 and
    // an oversized file.
    assert_eq!(name("[package]\nname = \"a::b\"\n"), None);
    assert_eq!(name("[package]\nname = \"open\n"), None);
    assert_eq!(name("[package]\nname = \"\"\n"), None);
    assert_eq!(name("[package]\nnames = \"a\"\n"), None);
    let long = "a".repeat(MAX_NAME_BYTES + 1);
    assert_eq!(name(&format!("[package]\nname = \"{long}\"\n")), None);
    assert_eq!(crate_name(b"[package]\nname = \"\xff\"\n"), None);
    let padding = "#".repeat(MAX_MANIFEST_BYTES);
    assert_eq!(name(&format!("[package]\nname = \"a\"\n{padding}")), None);
}
