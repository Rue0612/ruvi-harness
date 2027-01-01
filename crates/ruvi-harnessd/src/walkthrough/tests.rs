//! Walkthroughs built from small base and head graphs.

use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::graph::{FileInput, SymbolGraph};
use collective::cartography::refs::{FileRefs, RefKind, SymbolRef};
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use collective::cartography::written::Receiver;
use serde_json::{Value, json};

use super::*;

const LIB: &str = "src/lib.rs";
const STORE: &str = "src/store.rs";
const NOTES: &str = "src/notes.rs";

#[path = "deleted_tests.rs"]
mod deleted;
#[path = "hidden_tests.rs"]
mod hidden;
#[path = "layout_tests.rs"]
mod layout_tests;
#[path = "node_id_tests.rs"]
mod node_ids;
#[path = "runs_tests.rs"]
mod runs;

/// A symbol: qualname, kind, body (its hash), first line, and the names it
/// calls. A name after a dot is a method of an unknown value.
type Sym<'a> = (&'a str, SymbolKind, &'a str, u32, &'a [&'a str]);

fn file(path: &str, list: &[Sym<'_>]) -> (FileSymbols, FileRefs) {
    let records = list
        .iter()
        .map(|(qualname, kind, body, line, _)| {
            let mut hasher = Ast1Hasher::new();
            hasher.ident(body).unwrap();
            SymbolRecord {
                qualname: (*qualname).to_owned(),
                kind: *kind,
                hash: hasher.finish().unwrap(),
                lines: LineSpan {
                    start: *line,
                    end: *line + 2,
                },
            }
        })
        .collect();
    let mut refs: Vec<SymbolRef> = list
        .iter()
        .enumerate()
        .flat_map(|(from, (.., calls))| {
            calls.iter().map(move |name| SymbolRef {
                from: u32::try_from(from).unwrap(),
                kind: RefKind::Calls,
                path: vec![name.trim_start_matches('.').to_owned()],
                on: name.starts_with('.').then(Receiver::default),
            })
        })
        .collect();
    refs.sort();
    let refs = FileRefs {
        refs,
        ..FileRefs::default()
    };
    (FileSymbols::new(path.to_owned(), records).unwrap(), refs)
}

fn graph(files: &[(FileSymbols, FileRefs)]) -> SymbolGraph {
    let inputs: Vec<FileInput<'_>> = files.iter().map(|(s, r)| (s, r)).collect();
    SymbolGraph::build(&inputs)
}

fn changed(path: &str, status: Status) -> ChangedFile {
    ChangedFile {
        path: path.to_owned(),
        status,
        hidden: Vec::new(),
        build_code: false,
        script: false,
        same_text: None,
    }
}

fn node<'a>(flow: &'a Value, id: &str) -> &'a Value {
    flow["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == id)
        .unwrap_or_else(|| panic!("no node {id} in {flow}"))
}

fn ids(flow: &Value) -> Vec<String> {
    flow["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap().to_owned())
        .collect()
}

/// Base: `run` calls `save` and `old`; `save` uses nothing. Head: `save`
/// changed, `Disk` added and used by `save`, `old` removed while `run`
/// still calls it, `notes.rs` reformatted, `Cargo.toml` and `logo.png`
/// changed.
fn turn() -> (SymbolGraph, SymbolGraph, Vec<ChangedFile>) {
    let base = graph(&[
        file(LIB, &[("run", SymbolKind::Fn, "run", 1, &["save", "old"])]),
        file(
            STORE,
            &[
                ("save", SymbolKind::Fn, "save-1", 3, &[]),
                ("old", SymbolKind::Fn, "old", 9, &[]),
            ],
        ),
        file(NOTES, &[("note", SymbolKind::Fn, "note", 1, &[])]),
    ]);
    let head = graph(&[
        file(LIB, &[("run", SymbolKind::Fn, "run", 1, &["save", "old"])]),
        file(
            STORE,
            &[
                ("Disk", SymbolKind::Struct, "disk", 1, &[]),
                ("save", SymbolKind::Fn, "save-2", 5, &["Disk"]),
            ],
        ),
        file(NOTES, &[("note", SymbolKind::Fn, "note", 2, &[])]),
    ]);
    let files = vec![
        changed(STORE, Status::Changed),
        changed(NOTES, Status::Changed),
        changed("Cargo.toml", Status::Changed),
        changed("logo.png", Status::Changed),
    ];
    (base, head, files)
}

#[test]
fn a_turn_becomes_cohorts_risks_and_links() {
    let (base, head, files) = turn();
    let left_for_merge = vec![("logo.png".to_owned(), "binary".to_owned())];
    let flow = build_flow(&WalkthroughInput {
        base: &base,
        head: &head,
        files: &files,
        held: &left_for_merge,
    });
    assert_eq!(flow["active"], SUMMARY_NODE_ID);
    assert_eq!(
        ids(&flow),
        [
            "summary",
            "sym:src/store.rs:Disk:struct",
            "file:logo.png",
            "file:src/notes.rs",
            "sym:src/store.rs:save:fn",
            "sym:src/store.rs:old:fn",
            "file:Cargo.toml",
        ]
    );
    let actions = flow["actions"].as_array().unwrap();
    let ids: Vec<&Value> = actions.iter().map(|action| &action["id"]).collect();
    assert_eq!(ids, [MUTATE_ACTION_ID, FIND_ACTION_ID]);
    let disk = node(&flow, "sym:src/store.rs:Disk:struct");
    assert_eq!(disk["group"], "Data / Types");
    assert_eq!(disk["title"], "Disk · L1–3");
    assert_eq!(disk["body"], "Used by 1 symbol.");
    let line = |id: &str| node(&flow, id)["card"]["lines"][0][0].clone();
    let shown = |text: &str, style: &str| json!({ "text": text, "style": style });
    assert_eq!(
        line("sym:src/store.rs:Disk:struct"),
        shown("+ new struct", "ok")
    );
    let save = &node(&flow, "sym:src/store.rs:save:fn")["card"]["lines"][0];
    assert_eq!(
        *save,
        json!([shown("~ changed", "info"), shown(" · no test", "warn")])
    );
    assert_eq!(
        line("sym:src/store.rs:old:fn"),
        shown("− removed fn", "risk")
    );
    assert_eq!(line("summary")["style"], "muted");
    assert_eq!(
        disk["target"],
        json!({ "kind": "review", "file": STORE, "line": 0, "endLine": 2 })
    );
    let old = node(&flow, "sym:src/store.rs:old:fn");
    assert_eq!(old["kind"], "risk");
    assert_eq!(old["tags"], json!(["removed", "risk"]));
    assert_eq!(old["body"], "1 caller outside this change still names it.");
    let save = node(&flow, "sym:src/store.rs:save:fn");
    assert_eq!(
        save["body"],
        "1 caller outside this change.\nNo test found that reaches it."
    );
    assert_eq!(save["kind"], "explain");
    assert_eq!(save["tags"], json!(["changed", "risk"]));
    assert_eq!(node(&flow, "file:src/notes.rs")["kind"], "tip");
    assert_eq!(node(&flow, "file:Cargo.toml")["kind"], "risk");
    assert_eq!(node(&flow, "file:Cargo.toml")["group"], "API / Contracts");
    let logo = node(&flow, "file:logo.png");
    assert_eq!(logo["target"], json!({ "kind": "none" }));
    assert_eq!(logo["body"], "Not in the review: binary.");
    assert_eq!(
        flow["edges"],
        json!([{
            "from": "sym:src/store.rs:Disk:struct",
            "to": "sym:src/store.rs:save:fn",
            "label": "used by",
            "style": "default",
        }])
    );
    let summary = node(&flow, SUMMARY_NODE_ID)["body"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        summary.starts_with(
            "Can run on their own once accepted: Cargo.toml.\nNot in the review: logo.png (binary)."
        ),
        "{summary}"
    );
}

#[test]
fn too_many_nodes_collapse_to_files_then_directories() {
    let empty = graph(&[]);
    let input = |files: &[ChangedFile]| {
        build_flow(&WalkthroughInput {
            base: &empty,
            head: &empty,
            files,
            held: &[],
        })
    };
    let names: Vec<String> = (0..MAX_FLOW_NODES).map(|i| format!("f{i}")).collect();
    let symbols: Vec<Sym<'_>> = names
        .iter()
        .map(|n| (n.as_str(), SymbolKind::Fn, n.as_str(), 1, &[][..]))
        .collect();
    let head = graph(&[file(LIB, &symbols)]);
    let flow = build_flow(&WalkthroughInput {
        base: &empty,
        head: &head,
        files: &[changed(LIB, Status::Added)],
        held: &[],
    });
    assert_eq!(ids(&flow), ["summary", "file:src/lib.rs"]);
    assert_eq!(
        node(&flow, "file:src/lib.rs")["body"],
        format!("{MAX_FLOW_NODES} added, 0 changed, 0 removed symbols.")
    );
    let files: Vec<ChangedFile> = (0..MAX_FLOW_NODES)
        .map(|i| changed(&format!("d{}/f{i}.txt", i % 2), Status::Changed))
        .collect();
    let flow = input(&files);
    assert_eq!(ids(&flow), ["summary", "dir:d0", "dir:d1"]);
    let summary = node(&flow, SUMMARY_NODE_ID)["body"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        summary.contains("Shown as one node per directory."),
        "{summary}"
    );
}

#[test]
fn cohorts_follow_the_rules_in_order() {
    use SymbolKind::{Fn, Impl, Struct, Trait};
    assert_eq!(
        symbol_cohort("src/a.rs", "tests::x", Struct),
        Cohort::TestsDocs
    );
    assert_eq!(
        symbol_cohort("src/a_tests.rs", "x", Trait),
        Cohort::TestsDocs
    );
    assert_eq!(symbol_cohort("src/ui/a.rs", "T", Trait), Cohort::Api);
    assert_eq!(
        symbol_cohort("src/a.rs", "<Disk as Store>", Impl),
        Cohort::Api
    );
    assert_eq!(symbol_cohort("src/ui/a.rs", "S", Struct), Cohort::Ui);
    assert_eq!(symbol_cohort("src/a.rs", "S", Struct), Cohort::Data);
    assert_eq!(symbol_cohort("src/a.rs", "f", Fn), Cohort::Core);
    assert_eq!(file_cohort("README.md"), Cohort::TestsDocs);
    assert_eq!(file_cohort(".github/workflows/ci.yml"), Cohort::Api);
    assert!(is_risk_path(".github/workflows/ci.yml"));
    assert!(is_risk_path("crates/x/build.rs"));
    assert!(!is_risk_path("src/lib.rs"));
}

#[test]
fn long_titles_and_bodies_are_clipped() {
    assert_eq!(clip("abc", 3), "abc");
    assert_eq!(clip("abcd", 3), "ab…");
}

/// Verifies that only functions the graph shows no test for become a risk:
/// a chain of calls counts, an ambiguous one is said to be uncertain, and
/// code the graph cannot judge stays quiet.
#[test]
fn a_function_no_test_reaches_is_a_risk() {
    use SymbolKind::{Fn, Method, Struct};
    const TESTS: &str = "src/store_tests.rs";
    let head = graph(&[
        file(
            STORE,
            &[
                ("direct", Fn, "a", 1, &["inner"]),
                ("inner", Fn, "b", 4, &[]),
                ("lonely", Fn, "c", 7, &[]),
                ("main", Fn, "d", 10, &["lonely"]),
                ("<Disk as Display>::fmt", Method, "e", 13, &[]),
                ("Disk", Struct, "f", 16, &[]),
                ("A::twin", Method, "g", 19, &[]),
                ("B::twin", Method, "h", 22, &[]),
            ],
        ),
        file(
            TESTS,
            &[
                ("works", Fn, "t", 1, &["direct", ".twin"]),
                ("Fake::unused", Method, "u", 4, &[]),
            ],
        ),
    ]);
    let flow = build_flow(&WalkthroughInput {
        base: &graph(&[]),
        head: &head,
        files: &[changed(STORE, Status::Added), changed(TESTS, Status::Added)],
        held: &[],
    });
    let symbol = |path: &str, name: &str, kind: SymbolKind| {
        let found = node(&flow, &format!("sym:{path}:{name}:{kind}"));
        let body = found["body"].as_str().unwrap().to_owned();
        (found["tags"][1] == "risk", body)
    };
    let (risk, body) = symbol(STORE, "lonely", Fn);
    assert!(risk && body.ends_with(NO_TEST_FOUND), "{body}");
    let (risk, body) = symbol(STORE, "A::twin", Method);
    assert!(
        !risk && body.ends_with(test_reach::UNCERTAIN_TEST),
        "{body}"
    );
    for (path, name, kind) in [
        (STORE, "direct", Fn),
        (STORE, "inner", Fn),
        (STORE, "main", Fn),
        (STORE, "<Disk as Display>::fmt", Method),
        (STORE, "Disk", Struct),
        (TESTS, "Fake::unused", Method),
    ] {
        let (risk, body) = symbol(path, name, kind);
        assert!(!risk && !body.ends_with(NO_TEST_FOUND), "{name}: {body}");
    }
}

/// Verifies that a file split does not raise false risks: a moved function
/// is not "untested", and a moved test is not a removed one.
#[test]
fn moved_symbols_say_where_and_are_no_risk() {
    use SymbolKind::Fn;
    let old = graph(&[file(
        STORE,
        &[
            ("save", Fn, "a", 1, &[]),
            ("tests::works", Fn, "t", 5, &[]),
            ("stays", Fn, "s", 9, &[]),
        ],
    )]);
    let new = graph(&[
        file(
            NOTES,
            &[
                ("save", Fn, "a", 9, &[]),
                ("tests::works", Fn, "t", 12, &[]),
            ],
        ),
        file(STORE, &[("stays", Fn, "s", 1, &[])]),
    ]);
    let flow = build_flow(&WalkthroughInput {
        base: &old,
        head: &new,
        files: &[
            changed(STORE, Status::Changed),
            changed(NOTES, Status::Added),
        ],
        held: &[],
    });
    for name in ["save", "tests::works"] {
        let now = node(&flow, &format!("sym:{NOTES}:{name}:fn"));
        assert_eq!(now["kind"], "explain", "{now}");
        assert_eq!(now["body"], "Moved from src/store.rs, with the same code.");
        let before = node(&flow, &format!("sym:{STORE}:{name}:fn"));
        assert_eq!(before["kind"], "explain", "{before}");
        assert_eq!(
            before["body"],
            "Moved to src/notes.rs.\nNothing outside this change used it."
        );
    }
}

/// Verifies that only access the old version did not have is reported, and
/// that it is a risk in code but only a fact in tests.
#[test]
fn new_access_outside_the_program_is_a_risk() {
    use SymbolKind::Fn;
    // Calls are single segments in these fixtures, so a type stands for its
    // whole path (`std::process::Command`).
    let side = |save: &[&str], check: &[&str]| {
        graph(&[
            file(STORE, &[("save", Fn, save[0], 1, save)]),
            file("src/store_tests.rs", &[("check", Fn, check[0], 1, check)]),
        ])
    };
    let old = side(&["OpenOptions"], &["save"]);
    let new = side(
        &["Command", "OpenOptions", "TcpStream"],
        &["Command", "save"],
    );
    let flow = build_flow(&WalkthroughInput {
        base: &old,
        head: &new,
        files: &[
            changed(STORE, Status::Changed),
            changed("src/store_tests.rs", Status::Changed),
        ],
        held: &[],
    });
    let save = node(&flow, "sym:src/store.rs:save:fn");
    let body = save["body"].as_str().unwrap();
    assert!(
        body.ends_with("New here: starts processes, uses the network."),
        "{body}"
    );
    assert_eq!(save["kind"], "risk");
    let check = node(&flow, "sym:src/store_tests.rs:check:fn");
    let body = check["body"].as_str().unwrap();
    assert!(body.ends_with("New here: starts processes."), "{body}");
    assert_eq!(check["kind"], "explain");
}

/// Verifies that a caller the change left alone is a risk only when it no
/// longer reaches the moved function: here `lost` finds a new local `save`.
#[test]
fn a_moved_symbol_is_a_risk_when_a_caller_loses_it() {
    use SymbolKind::Fn;
    const KEEPS: &str = "src/keeps.rs";
    const LOSES: &str = "src/loses.rs";
    let keeps = || file(KEEPS, &[("kept", Fn, "k", 1, &["save"])]);
    let old = [
        file(STORE, &[("save", Fn, "a", 1, &[])]),
        keeps(),
        file(LOSES, &[("lost", Fn, "l", 1, &["save"])]),
    ];
    let new = [
        file(NOTES, &[("save", Fn, "a", 9, &[])]),
        keeps(),
        file(
            LOSES,
            &[
                ("lost", Fn, "l", 1, &["save"]),
                ("save", Fn, "other", 5, &[]),
            ],
        ),
    ];
    let before = |new: &[(FileSymbols, FileRefs)]| {
        let flow = build_flow(&WalkthroughInput {
            base: &graph(&old),
            head: &graph(new),
            files: &[
                changed(STORE, Status::Changed),
                changed(NOTES, Status::Added),
                changed(LOSES, Status::Changed),
            ],
            held: &[],
        });
        let moved = node(&flow, &format!("sym:{STORE}:save:fn"));
        (
            moved["kind"] == "risk",
            moved["body"].as_str().unwrap().to_owned(),
        )
    };
    let (risk, body) = before(&new);
    assert!(risk, "{body}");
    assert_eq!(
        body,
        "Moved to src/notes.rs.\n1 caller outside this change doesn't find it there."
    );
    // `lost` went away with its file, so only `kept` is left to ask.
    let (risk, body) = before(&[file(NOTES, &[("save", Fn, "a", 9, &[])]), keeps()]);
    assert!(!risk, "{body}");
    assert_eq!(
        body,
        "Moved to src/notes.rs.\nEvery caller outside this change finds it there."
    );
}
