//! `repo_map` over a fixed set of indexed files.

use std::sync::{Arc, Mutex};

use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
use serde_json::json;

use super::*;

fn record(qualname: &str, start: u32, end: u32) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(qualname).unwrap();
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind: SymbolKind::Fn,
        hash: hasher.finish().unwrap(),
        lines: LineSpan { start, end },
    }
}

/// Three files, given out of order.
#[derive(Debug)]
struct Fixed;

impl MapSource for Fixed {
    fn files(&self, _query: MapQuery<'_>) -> Result<MapFiles, String> {
        let file = |path: &str, name: &str| {
            FileSymbols::new(path.to_owned(), vec![record(name, 1, 3)]).unwrap()
        };
        Ok(MapFiles {
            files: vec![
                file("src/b.rs", "bee"),
                file("tests/c.rs", "sea"),
                file("src/a.rs", "ay"),
            ],
            unindexed: 0,
        })
    }
}

/// Indexing failed.
#[derive(Debug)]
struct Broken;

impl MapSource for Broken {
    fn files(&self, _query: MapQuery<'_>) -> Result<MapFiles, String> {
        Err("the parser helper is not installed".to_owned())
    }
}

fn map() -> SurgicalMap {
    SurgicalMap::new(Box::new(Fixed))
}

/// Files are sorted by path, so the same tree always renders the same
/// bytes, and each symbol shows its kind, name and lines.
#[test]
fn map_lists_files_in_path_order() {
    let text = map().repo_map(&json!({})).unwrap();
    assert!(text.starts_with("MAP 3 files, 3 symbols\n"), "{text}");
    let a = text.find("src/a.rs").unwrap();
    let b = text.find("src/b.rs").unwrap();
    let c = text.find("tests/c.rs").unwrap();
    assert!(a < b && b < c, "{text}");
    assert!(text.contains("fn ay L1-3"), "{text}");
    assert!(!text.contains("next page"), "{text}");
}

/// `path_prefix` keeps only the files under it.
#[test]
fn prefix_narrows_the_map() {
    let text = map().repo_map(&json!({ "path_prefix": "src/" })).unwrap();
    assert!(text.starts_with("MAP 2 files"), "{text}");
    assert!(!text.contains("tests/c.rs"), "{text}");
}

/// A budget that holds one file pages: the last line names the `after`
/// path, and the next call starts right after it, so no file is skipped.
#[test]
fn a_small_budget_pages_through_every_file() {
    let tools = map();
    let mut after = Some(String::new());
    let mut seen = Vec::new();
    for _ in 0..4 {
        let mut arguments = json!({ "max_bytes": 40 });
        if let Some(after) = &after {
            arguments["after"] = json!(after);
        }
        let text = tools.repo_map(&arguments).unwrap();
        for path in ["src/a.rs", "src/b.rs", "tests/c.rs"] {
            if text.lines().any(|line| line == path) {
                seen.push(path);
            }
        }
        after = text
            .lines()
            .find_map(|line| line.strip_prefix(NEXT_PAGE_PREFIX))
            .map(str::to_owned);
        if after.is_none() {
            break;
        }
    }
    assert_eq!(seen, ["src/a.rs", "src/b.rs", "tests/c.rs"]);
}

/// Forty files of one directory.
#[derive(Debug)]
struct Many;

impl MapSource for Many {
    fn files(&self, _query: MapQuery<'_>) -> Result<MapFiles, String> {
        let file = |n| FileSymbols::new(format!("src/f{n}.rs"), vec![record("ay", 1, 3)]).unwrap();
        Ok(MapFiles {
            files: (10..50).map(file).collect(),
            unindexed: 1,
        })
    }
}

/// A project too big for the budget is answered whole, with less detail,
/// and not with its first files.
#[test]
fn a_map_that_does_not_fit_names_every_file() {
    let map = SurgicalMap::new(Box::new(Many));
    let text = map.repo_map(&json!({ "max_bytes": 600 })).unwrap();
    for n in 10..50 {
        assert!(text.contains(&format!("  f{n}.rs 1\n")), "{text}");
    }
    assert!(!text.contains("fn ay"), "{text}");
    assert!(!text.contains(NEXT_PAGE_PREFIX), "{text}");
    assert!(text.contains("1 Rust files could not be indexed"), "{text}");
    let part = json!({ "max_bytes": 600, "path_prefix": "src/f4" });
    assert!(map.repo_map(&part).unwrap().contains("fn ay L1-3"));
}

/// Bad arguments and a failed index are explained to the agent.
#[test]
fn errors_are_explained() {
    assert!(
        map()
            .repo_map(&json!({ "max_bytes": 0 }))
            .unwrap_err()
            .contains("max_bytes")
    );
    assert!(
        map()
            .repo_map(&json!({ "after": 3 }))
            .unwrap_err()
            .contains("after")
    );
    let err = SurgicalMap::new(Box::new(Broken))
        .repo_map(&json!({}))
        .unwrap_err();
    assert!(err.contains("parser helper"), "{err}");
}

/// Files that could not be indexed are counted, never silently missing.
#[test]
fn unindexed_files_are_counted() {
    #[derive(Debug)]
    struct OneBad;
    impl MapSource for OneBad {
        fn files(&self, _query: MapQuery<'_>) -> Result<MapFiles, String> {
            Ok(MapFiles {
                files: Vec::new(),
                unindexed: 1,
            })
        }
    }
    let text = SurgicalMap::new(Box::new(OneBad))
        .repo_map(&json!({}))
        .unwrap();
    assert!(text.contains("1 Rust files could not be indexed"), "{text}");
}

/// `repo_map` forwards both `path_prefix` and `after` into [`MapSource::files`].
#[test]
fn repo_map_forwards_prefix_and_after_to_source() {
    type RecordedQueries = Arc<Mutex<Vec<(String, Option<String>)>>>;

    #[derive(Debug)]
    struct Recording {
        seen: RecordedQueries,
    }
    impl MapSource for Recording {
        fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
            self.seen
                .lock()
                .unwrap()
                .push((query.path_prefix.to_owned(), query.after.map(str::to_owned)));
            Ok(MapFiles::default())
        }
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let tools = SurgicalMap::new(Box::new(Recording {
        seen: Arc::clone(&seen),
    }));
    let _ = tools.repo_map(&json!({})).unwrap();
    let _ = tools
        .repo_map(&json!({ "path_prefix": "crates/a/", "after": "crates/a/lib.rs" }))
        .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            (String::new(), None),
            ("crates/a/".to_owned(), Some("crates/a/lib.rs".to_owned())),
        ]
    );
}
