//! Invisible characters on the map.

use super::*;
use crate::review::hidden_lines;

const RLO: &str = "Invisible characters on line 4: U+202E.\n";

fn hiding(path: &str, text: &str) -> ChangedFile {
    ChangedFile {
        hidden: hidden_lines("", text),
        ..changed(path, Status::Changed)
    }
}

/// `save` on lines 3 to 5 of `STORE`, changed.
fn flow(files: &[ChangedFile]) -> Value {
    let side = |body| graph(&[file(STORE, &[("save", SymbolKind::Fn, body, 3, &[])])]);
    build_flow(&WalkthroughInput {
        base: &side("old"),
        head: &side("new"),
        files,
        held: &[],
    })
}

fn body(node: &Value) -> &str {
    node["body"].as_str().unwrap()
}

#[test]
fn a_symbol_with_an_invisible_character_is_a_risk() {
    let flow = flow(&[hiding(STORE, "\n\n\na\u{202e}b\n")]);
    let save = node(&flow, "sym:src/store.rs:save:fn");
    assert_eq!(save["kind"], "risk");
    assert_eq!(save["tags"], json!(["changed", "risk"]));
    assert!(body(save).starts_with(RLO), "{save}");
    let card = save["card"].to_string();
    assert!(card.contains("· invisible characters"), "{card}");
    assert!(!ids(&flow).contains(&"file:src/store.rs".to_owned()));
}

/// A comment belongs to no symbol, and to no changed one when only it
/// changed.
#[test]
fn an_invisible_character_outside_the_changed_symbols_gets_a_file_node() {
    let flow = flow(&[
        hiding(STORE, "\u{200b}\n\n\n\n"),
        hiding(NOTES, "\n\n\n\u{202e}"),
    ]);
    let save = node(&flow, "sym:src/store.rs:save:fn");
    assert!(!body(save).contains("Invisible"), "{save}");
    let store = node(&flow, "file:src/store.rs");
    assert_eq!(store["kind"], "risk");
    assert!(
        body(store).starts_with("Invisible characters on line 1: U+200B."),
        "{store}"
    );
    let notes = node(&flow, "file:src/notes.rs");
    assert_eq!(notes["kind"], "risk");
    assert!(body(notes).starts_with(RLO), "{notes}");
}

#[test]
fn an_invisible_character_in_a_name_is_a_risk() {
    let path = "docs/a\u{200b}.md";
    let flow = flow(&[changed(path, Status::Added)]);
    let named = node(&flow, &format!("file:{path}"));
    assert_eq!(named["kind"], "risk");
    assert!(
        body(named).starts_with("Invisible characters in the name: U+200B.\n"),
        "{named}"
    );
}

#[test]
fn long_lists_are_cut_and_counted() {
    let text = "\u{200b}\u{200c}\u{200e}\u{202e}\n".repeat(6);
    let flow = flow(&[hiding(NOTES, &text)]);
    let notes = node(&flow, "file:src/notes.rs");
    assert!(
        body(notes).starts_with(
            "Invisible characters on lines 1, 2, 3 and 3 more: U+200B, U+200C, U+200E and 1 more.\n"
        ),
        "{notes}"
    );
}

#[test]
fn a_collapsed_node_still_says_it() {
    let mut files: Vec<ChangedFile> = (0..MAX_FLOW_NODES)
        .map(|i| changed(&format!("docs/f{i}.txt"), Status::Changed))
        .collect();
    files.push(hiding("docs/x.txt", "\u{202e}"));
    let flow = flow(&files);
    let docs = node(&flow, "dir:docs");
    assert_eq!(docs["kind"], "risk");
    assert!(
        body(docs).starts_with("Has invisible characters.\n"),
        "{docs}"
    );
}
