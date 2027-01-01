//! Tests for the parts of a program and what changed in them.

use super::graph::SymbolGraph;
use super::graph_tests::{build, reference, symbols};
use super::parts::{Change, Part, Parts, programs};
use super::refs::{FileRefs, Import, RefKind};
use super::symbol::SymbolKind;

/// A file of crate `app` with one function `name` whose text is `body` and
/// which calls each of `calls`.
type File<'a> = (&'a str, &'a str, &'a str, &'a [&'a [&'a str]]);

fn graph(files: &[File<'_>]) -> SymbolGraph {
    let inputs: Vec<_> = files
        .iter()
        .map(|(path, name, body, calls)| {
            let refs = calls
                .iter()
                .map(|call| reference(0, RefKind::Calls, call))
                .collect();
            let imports: Vec<Import> = Vec::new();
            let path = format!("crates/app/src/{path}");
            let file = symbols(&path, &[(*name, SymbolKind::Fn, *body)]);
            (
                file,
                FileRefs {
                    refs,
                    imports,
                    written: Vec::new(),
                },
            )
        })
        .collect();
    build(&inputs)
}

const BEFORE: &[File<'_>] = &[
    ("main.rs", "main", "main", &[&["chat_feed", "feed"]]),
    ("chat.rs", "open", "open", &[&["store", "disk", "save"]]),
    ("chat_feed.rs", "feed", "feed", &[&["chat", "open"]]),
    ("chat_tests.rs", "check", "check", &[&["help", "say"]]),
    ("help.rs", "say", "say", &[]),
    ("store/mod.rs", "load", "load", &[]),
    ("store/disk.rs", "save", "save", &[]),
    ("test_daemon.rs", "fake", "fake", &[]),
];

fn app(head: &SymbolGraph, base: Option<&SymbolGraph>) -> Parts {
    let mut found = programs(head, base);
    let app = found.remove("crates/app").expect("the program");
    assert!(found.is_empty(), "{found:?}");
    app
}

fn names<'a>(of: impl IntoIterator<Item = &'a String>) -> Vec<&'a str> {
    of.into_iter().map(String::as_str).collect()
}

#[test]
fn files_become_the_parts_that_their_names_say() {
    // Verifies that files with the same first word join, a directory is one
    // part, and that tests and the root of the program are none.
    let app = app(&graph(BEFORE), None);
    assert_eq!(names(app.keys()), ["chat", "help", "store"]);
    let chat = &app["chat"];
    assert_eq!(
        names(&chat.files),
        ["crates/app/src/chat.rs", "crates/app/src/chat_feed.rs"]
    );
    assert_eq!(chat.main_file("chat"), Some("crates/app/src/chat.rs"));
    let store = &app["store"];
    assert_eq!(
        store.main_file("store"),
        Some("crates/app/src/store/mod.rs")
    );
    assert_eq!(
        (names(&chat.needs), names(&store.users)),
        (vec!["store"], vec!["chat"])
    );
    // Only a test uses it, which says nothing about the program.
    assert_eq!(app["help"].users.len(), 0);
    assert!(app.values().all(|part| part.changed.is_empty()));
}

#[test]
fn a_change_says_what_it_is_and_who_uses_it() {
    let mut after = BEFORE.to_vec();
    after[1] = (
        "chat.rs",
        "open",
        "open",
        &[&["store", "disk", "save"], &["help", "say"]],
    );
    after[4] = ("help.rs", "say", "louder", &[]);
    after[5] = ("store/mod.rs", "reload", "reload", &[]);
    let app = app(&graph(&after), Some(&graph(BEFORE)));
    let changes = |part: &Part| -> Vec<(String, Change)> {
        let changed = part.changed.iter();
        changed.map(|c| (c.qualname.clone(), c.change)).collect()
    };
    assert_eq!(changes(&app["help"]), [("say".to_owned(), Change::Changed)]);
    assert_eq!(names(&app["help"].changed[0].users), ["chat"]);
    assert_eq!(
        changes(&app["store"]),
        [
            ("reload".to_owned(), Change::Added),
            ("load".to_owned(), Change::Removed)
        ]
    );
    // The same text now needs one part more.
    assert_eq!(changes(&app["chat"]), []);
    assert_eq!(names(&app["chat"].new_needs), ["help"]);
}

#[test]
fn a_part_that_is_gone_still_shows_what_it_had() {
    let after: Vec<_> = BEFORE
        .iter()
        .filter(|f| f.0 != "help.rs")
        .copied()
        .collect();
    let app = app(&graph(&after), Some(&graph(BEFORE)));
    let help = &app["help"];
    assert_eq!((help.files.len(), help.changed.len()), (0, 1));
    assert_eq!(help.changed[0].change, Change::Removed);
}

#[test]
fn a_program_at_the_root_has_no_directory() {
    let file = symbols("src/ui.rs", &[("draw", SymbolKind::Fn, "draw")]);
    let found = programs(&build(&[(file, FileRefs::default())]), None);
    assert_eq!(names(found.keys()), [""]);
    assert_eq!(names(found[""].keys()), ["ui"]);
}

#[test]
fn changes_of_one_part_say_which_of_them_they_use() {
    let mut after = BEFORE.to_vec();
    after[1].2 = "opens more";
    after[2].2 = "feeds more";
    let app = app(&graph(&after), Some(&graph(BEFORE)));
    let changed = app["chat"].changed.iter();
    let uses: Vec<_> = changed
        .map(|c| (&*c.qualname, c.uses.iter().collect()))
        .collect();
    let none: Vec<&usize> = Vec::new();
    assert_eq!(uses, [("open", none), ("feed", vec![&0])]);
}
