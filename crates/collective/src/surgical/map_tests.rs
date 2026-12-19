//! Tests for `repo_map`.

use super::map::*;
use super::read_tests::record;
use crate::cartography::symbol::{FileSymbols, SymbolKind};

fn file(path: &str) -> FileSymbols {
    FileSymbols::new(
        path.to_owned(),
        vec![
            record("Store::save", SymbolKind::Method, 6, 8),
            record("Store", SymbolKind::Struct, 1, 2),
            record("Store", SymbolKind::Impl, 4, 9),
        ],
    )
    .unwrap()
}

#[test]
fn map_lists_files_by_path_and_nests_symbols_by_qualname() {
    // Verifies the exact, sorted rendering: files by path, symbols by line,
    // methods indented under their impl.
    let files = [file("src/b.rs"), file("src/a.rs")];
    let map = repo_map(&files, MapOptions::default());
    let block = "  struct Store L1-2\n  impl Store L4-9\n    method save L6-8\n";
    assert_eq!(
        map.text,
        format!("MAP 2 files, 6 symbols\nsrc/a.rs\n{block}src/b.rs\n{block}")
    );
    assert_eq!(map.files_shown, 2);
    assert_eq!(map.files_omitted, 0);
}

#[test]
fn map_filters_by_path_prefix() {
    // Verifies the prefix is how an agent narrows a large tree.
    let files = [file("crates/a/src/lib.rs"), file("crates/b/src/lib.rs")];
    let options = MapOptions {
        path_prefix: "crates/b/",
        ..MapOptions::default()
    };
    let map = repo_map(&files, options);
    assert!(
        map.text
            .starts_with("MAP 1 files, 3 symbols\ncrates/b/src/lib.rs\n")
    );
    assert!(!map.text.contains("crates/a/"));
}

#[test]
fn map_stops_at_the_budget_and_counts_what_it_left_out() {
    // Verifies the byte budget holds and the trailer tells the agent what is
    // missing, so nothing is dropped silently.
    let files: Vec<FileSymbols> = (0..10).map(|n| file(&format!("src/f{n}.rs"))).collect();
    let options = MapOptions {
        path_prefix: "",
        max_bytes: 200,
    };
    let map = repo_map(&files, options);
    assert!(map.files_shown > 0 && map.files_shown < 10);
    assert_eq!(map.files_shown + map.files_omitted, 10);
    assert_eq!(map.symbols_omitted, map.files_omitted * 3);
    let trailer = format!(
        "… {} more files ({} symbols) not shown; narrow the path prefix\n",
        map.files_omitted, map.symbols_omitted
    );
    assert!(map.text.ends_with(&trailer));
}

#[test]
fn map_budget_is_capped() {
    // Verifies a caller cannot ask for an unbounded map.
    let files: Vec<FileSymbols> = (0..4000)
        .map(|n| file(&format!("src/f{n:04}.rs")))
        .collect();
    let options = MapOptions {
        path_prefix: "",
        max_bytes: usize::MAX,
    };
    let map = repo_map(&files, options);
    assert!(map.text.len() <= MAX_MAP_BYTES + 256);
    assert!(map.files_omitted > 0);
}

#[test]
fn map_is_byte_stable_whatever_the_input_order() {
    // Verifies the rendering depends on the tree alone, which keeps it a
    // stable prompt prefix.
    let forward = [file("src/a.rs"), file("src/b.rs")];
    let backward = [file("src/b.rs"), file("src/a.rs")];
    assert_eq!(
        repo_map(&forward, MapOptions::default()),
        repo_map(&backward, MapOptions::default())
    );
}
