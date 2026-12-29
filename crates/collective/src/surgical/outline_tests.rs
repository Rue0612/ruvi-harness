//! Tests for `repo_outline`.

use super::map::MapOptions;
use super::outline::repo_outline;
use super::read_tests::record;
use crate::cartography::symbol::{FileSymbols, SymbolKind};

fn file(path: &str, symbols: u32) -> FileSymbols {
    let records = (1..=symbols)
        .map(|n| record(&format!("f{n}"), SymbolKind::Fn, n, n))
        .collect();
    FileSymbols::new(path.to_owned(), records).unwrap()
}

fn tree() -> Vec<FileSymbols> {
    vec![
        file("crates/b/src/lib.rs", 4),
        file("build.rs", 1),
        file("crates/a/src/net/tcp.rs", 3),
        file("crates/a/src/lib.rs", 2),
    ]
}

fn outline(prefix: &str, max_bytes: usize) -> Option<String> {
    let options = MapOptions {
        path_prefix: prefix,
        max_bytes,
    };
    repo_outline(&tree(), options)
}

/// The lines between the two sentences that explain them.
fn listed(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    lines[2..lines.len() - 1].to_vec()
}

#[test]
fn every_file_is_named_when_the_names_fit() {
    let text = outline("", 1000).unwrap();
    assert!(text.starts_with("MAP 4 files, 10 symbols\n"), "{text}");
    assert_eq!(
        listed(&text),
        [
            "./",
            "  build.rs 1",
            "crates/a/src/",
            "  lib.rs 2",
            "crates/a/src/net/",
            "  tcp.rs 3",
            "crates/b/src/",
            "  lib.rs 4",
        ]
    );
    assert!(text.contains("path_prefix"), "{text}");
}

/// Files, then directories, then the ones above: whatever the budget, the
/// counts always add up to the whole tree.
#[test]
fn a_smaller_budget_leaves_out_detail_and_never_a_file() {
    let mut files = vec![file("build.rs", 1)];
    for directory in ["a/src", "a/src/net", "b/src"] {
        files.extend((0..10).map(|n| file(&format!("crates/{directory}/f{n}.rs"), 2)));
    }
    let outline = |max_bytes| {
        let options = MapOptions {
            path_prefix: "",
            max_bytes,
        };
        repo_outline(&files, options)
    };
    let every_file = outline(1000).unwrap();
    assert!(every_file.contains("  f9.rs 2\n"), "{every_file}");
    assert_eq!(
        listed(&outline(250).unwrap()),
        [
            "./ 1 files, 1 symbols",
            "crates/a/src/ 10 files, 20 symbols",
            "crates/a/src/net/ 10 files, 20 symbols",
            "crates/b/src/ 10 files, 20 symbols",
        ]
    );
    assert_eq!(
        listed(&outline(130).unwrap()),
        ["./ 1 files, 1 symbols", "crates/ 30 files, 60 symbols"]
    );
    assert_eq!(listed(&outline(100).unwrap()), ["./ 31 files, 61 symbols"]);
    assert_eq!(outline(40), None);
}

#[test]
fn the_prefix_narrows_it() {
    let text = outline("crates/a/", 1000).unwrap();
    assert!(text.starts_with("MAP 2 files, 5 symbols\n"), "{text}");
    assert!(!text.contains("crates/b/"), "{text}");
    assert_eq!(outline("nothing/", 1000), None);
}
