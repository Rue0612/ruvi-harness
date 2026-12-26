use std::fmt::Write as _;

use super::start_map::{START_MAP_BYTES, start_map};
use crate::cartography::symbol::{FileSymbols, SymbolKind};
use crate::plan::Plan;
use crate::surgical::read_tests::record;

const EXAMPLE: &str = include_str!("../plan/example.toml");
const TASK: &str = "show-tokens";
/// The file the task owns, and the one of the contract it needs.
const OWNED: &str = "crates/ruvi-harness/src/chats_view.rs";
const CONTRACT: &str = "crates/ruvi-harnessd/src/chats/mod.rs";
const BESIDE: &str = "crates/ruvi-harness/src/chats_view_tests.rs";
const FAR: &str = "docs/example.rs";

fn plan() -> Plan {
    Plan::from_toml(EXAMPLE).unwrap()
}

/// A file with as many functions as told.
fn file(path: &str, functions: u32) -> FileSymbols {
    let record = |n| {
        let mut name = String::from("function");
        write!(name, "_{n:04}").unwrap();
        record(&name, SymbolKind::Fn, n, n)
    };
    FileSymbols::new(path.to_owned(), (1..=functions).map(record).collect()).unwrap()
}

#[test]
fn a_small_project_is_shown_whole() {
    let files = [file(FAR, 1), file(OWNED, 2)];
    let text = start_map(&plan(), TASK, &files).unwrap();
    assert!(text.contains("2 of the 2 Rust files"), "{text}");
    for part in [FAR, OWNED, "  fn function_0002 L2-2"] {
        assert!(text.contains(part), "missing: {part}\n{text}");
    }
}

#[test]
fn the_nearest_files_come_first_under_the_budget() {
    // Each is about a third of the budget.
    let files = [FAR, BESIDE, CONTRACT, OWNED].map(|path| file(path, 100));
    let text = start_map(&plan(), TASK, &files).unwrap();
    assert!(text.contains("3 of the 4 Rust files"), "{text}");
    assert!(!text.contains(FAR), "{text}");
    let map = text.split_once("MAP ").unwrap().1;
    assert!(map.len() <= START_MAP_BYTES, "{}", map.len());
}

#[test]
fn a_long_file_of_the_task_does_not_hide_its_neighbours() {
    let files = [file(OWNED, 2_000), file(BESIDE, 1)];
    let text = start_map(&plan(), TASK, &files).unwrap();
    assert!(text.contains(BESIDE), "{text}");
    assert!(!text.contains("function_2000"), "{text}");
}

#[test]
fn nothing_is_added_without_code_or_without_the_task() {
    assert_eq!(start_map(&plan(), TASK, &[]), None);
    assert_eq!(start_map(&plan(), "other", &[file(OWNED, 1)]), None);
}
