//! Tests for the names of the standard library's methods.

use super::std_names::{METHODS, is_std_method};

#[test]
fn the_list_is_sorted_and_has_only_method_names() {
    // Verifies the file is sorted with no name twice, so that a change to it
    // is easy to read, and that every line is a plain method name.
    let names: Vec<&str> = METHODS.lines().collect();
    assert!(names.is_sorted_by(|left, right| left < right));
    assert!(names.iter().all(|name| {
        name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    }));
}

#[test]
fn common_methods_are_known_and_ordinary_names_are_not() {
    for name in [
        "len",
        "map",
        "clone",
        "contains",
        "push",
        "unwrap_or_default",
    ] {
        assert!(is_std_method(name), "{name}");
    }
    for name in ["", "Len", "save", "blast_radius", "helper", "println"] {
        assert!(!is_std_method(name), "{name}");
    }
}
