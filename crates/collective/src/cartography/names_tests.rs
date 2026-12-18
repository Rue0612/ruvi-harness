//! Tests for name handling.

use super::names::*;

fn strings(segments: &[&str]) -> Vec<String> {
    segments.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn file_paths_give_crate_and_module() {
    // Verifies crate names come from the directory above the source
    // directory (dashes become underscores), and lib, main and mod files
    // stand for their directory's module.
    let place = FilePlace::of("crates/ruvi-harnessd/src/git_reader/mod.rs");
    assert_eq!(place.crate_name.as_deref(), Some("ruvi_harnessd"));
    assert_eq!(place.module, strings(&["git_reader"]));
    assert_eq!(
        FilePlace::of("crates/collective/src/lib.rs").module,
        Vec::<String>::new()
    );
    let place = FilePlace::of("src/a/b.rs");
    assert_eq!(place.crate_name, None);
    assert_eq!(place.module, strings(&["a", "b"]));
    assert_eq!(
        FilePlace::of("crates/x/tests/indexer/real.rs").module,
        strings(&["indexer", "real"])
    );
    assert_eq!(FilePlace::of("build.rs").module, strings(&["build"]));
}

#[test]
fn full_names_join_crate_module_and_qualname() {
    // Verifies a symbol's full name and that qualified self types stay one
    // segment.
    let place = FilePlace::of("crates/store/src/disk.rs");
    assert_eq!(
        place.full_name("<Disk as io::Write>::write"),
        strings(&["store", "disk", "<Disk as io::Write>", "write"])
    );
    assert_eq!(qualname_segments("").count(), 0);
}

#[test]
fn path_keys_drop_keywords_and_name_the_crate() {
    // Verifies `crate` becomes the crate name (or disappears without one)
    // and scope keywords are dropped.
    let path = strings(&["crate", "store", "Disk"]);
    assert_eq!(
        path_key(&path, Some("app")),
        strings(&["app", "store", "Disk"])
    );
    assert_eq!(path_key(&path, None), strings(&["store", "Disk"]));
    assert_eq!(
        path_key(&strings(&["super", "Self", "new"]), Some("app")),
        strings(&["new"])
    );
}

#[test]
fn scope_checks_follow_segments() {
    // Verifies scope membership and shared scope work on whole segments,
    // never on string prefixes.
    assert!(in_scope("tests::roundtrip", "tests"));
    assert!(in_scope("anything", ""));
    assert!(!in_scope("tests_more::x", "tests"));
    assert_eq!(shared_scope("Foo::bar", "Foo::baz"), 1);
    assert_eq!(shared_scope("Foo::bar", "Foobar::bar"), 0);
    assert!(ends_with(&strings(&["a", "b"]), &strings(&["b"])));
    assert!(!ends_with(&strings(&["a", "b"]), &[]));
}
