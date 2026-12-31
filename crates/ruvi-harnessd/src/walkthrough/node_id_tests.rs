//! Ids that Ruvi takes, whatever a path and a name are.

use super::*;

/// The test that opened a review without its map.
const LONG: &str = "tests::a_search_that_wraps_around_the_end_of_the_file_goes_on";
const DEEP: &str = "crates/ruvi-core/src/editor/commands/search_and_replace_tests.rs";

fn new_files(files: &[(FileSymbols, FileRefs)], changed: &[ChangedFile]) -> Value {
    build_flow(&WalkthroughInput {
        base: &graph(&[]),
        head: &graph(files),
        files: changed,
        held: &[],
    })
}

/// Checks the ids as Ruvi does, and that every link has its nodes.
fn assert_ruvi_takes(flow: &Value) {
    let all = ids(flow);
    let once: BTreeSet<&String> = all.iter().collect();
    assert_eq!(once.len(), all.len(), "{all:?}");
    for id in &all {
        assert!(id.chars().count() <= MAX_NODE_ID_CHARS, "{id}");
        assert!(!id.contains(char::is_control), "{id:?}");
    }
    for edge in flow["edges"].as_array().unwrap() {
        for end in ["from", "to"] {
            assert!(all.iter().any(|id| edge[end] == **id), "{edge}");
        }
    }
}

#[test]
fn long_names_with_the_same_start_have_ids_of_their_own() {
    use SymbolKind::Fn;
    let other = format!("{LONG}_and_back");
    let list: &[Sym<'_>] = &[
        (LONG, Fn, "a", 1, &[]),
        (
            &other,
            Fn,
            "b",
            4,
            &["a_search_that_wraps_around_the_end_of_the_file_goes_on"],
        ),
    ];
    let elsewhere = DEEP.replace("ruvi-core", "ruvi-tui");
    let flow = new_files(
        &[file(DEEP, list), file(&elsewhere, list)],
        &[
            changed(DEEP, Status::Added),
            changed(&elsewhere, Status::Added),
        ],
    );
    assert_eq!(ids(&flow).len(), 5);
    assert_ruvi_takes(&flow);
    assert_ne!(flow["edges"], json!([]));

    // What comes later finds the node and its symbol by the same id.
    let key = SymbolKey {
        path: DEEP.to_owned(),
        qualname: LONG.to_owned(),
        kind: Fn,
    };
    let id = symbol_node_id(&key);
    assert_eq!(node(&flow, &id)["target"]["file"], DEEP);
    assert_eq!(flow[SYMBOLS_FIELD][&id]["qualname"], LONG);
}

#[test]
fn long_and_odd_paths_have_ids_of_their_own() {
    let deep = "a/".repeat(MAX_NODE_ID_CHARS);
    let paths = [
        format!("{deep}one.md"),
        format!("{deep}two.md"),
        "odd\nname.md".to_owned(),
        "oddname.md".to_owned(),
    ];
    let files = paths.each_ref().map(|path| changed(path, Status::Added));
    let flow = new_files(&[], &files);
    assert_eq!(ids(&flow).len(), 1 + paths.len());
    assert_ruvi_takes(&flow);

    // One node per directory.
    let many: Vec<ChangedFile> = (0..=MAX_FLOW_NODES)
        .map(|at| changed(&format!("{deep}{}/{at}.md", at % 2), Status::Added))
        .collect();
    let flow = new_files(&[], &many);
    assert_eq!(ids(&flow).len(), 3);
    assert_ruvi_takes(&flow);
}

/// An id is found again after an update of the harness, so it may not change.
#[test]
fn ids_stay_the_same() {
    assert_eq!(file_node_id("src/lib.rs"), "file:src/lib.rs");
    let fits = "a".repeat(MAX_NODE_ID_CHARS - "file:".len());
    assert_eq!(file_node_id(&fits), format!("file:{fits}"));
    assert_eq!(
        file_node_id(&format!("{fits}a")),
        "file#f8b8aba652e5b3cde6bc74bcb7bff152:e3b0c44298fc1c149afbf4c8996fb924"
    );
}

#[test]
fn an_id_says_which_file_it_is_of() {
    let key = SymbolKey {
        path: DEEP.to_owned(),
        qualname: LONG.to_owned(),
        kind: SymbolKind::Fn,
    };
    for id in [symbol_node_id(&key), file_node_id(DEEP)] {
        assert!(names_file(&id, DEEP), "{id}");
        assert!(!names_file(&id, STORE), "{id}");
    }
}
