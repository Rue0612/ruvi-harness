//! Layout, parity and scaling tests for `walkthrough::layout::edges` and
//! `walkthrough::build_flow`.

use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::graph::{FileInput, SymbolGraph};
use collective::cartography::refs::{FileRefs, RefKind, SymbolRef};
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use serde_json::json;

use super::super::{ChangedFile, MAX_FLOW_EDGES, Status, WalkthroughInput, build_flow};
use super::{LIB, STORE, changed, file, graph, turn};

fn symbol(name: &str, kind: SymbolKind, body: &str, line: u32) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(body).unwrap();
    SymbolRecord {
        qualname: name.to_owned(),
        kind,
        hash: hasher.finish().unwrap(),
        lines: LineSpan {
            start: line,
            end: line + 1,
        },
    }
}

#[test]
fn layout_edges_preserve_edge_index_order_and_parallel_edge_labels() {
    // Two shown symbols with parallel edges: `Implements` before `Calls` keeps
    // "implemented by", while `Calls` before `Implements` keeps "used by".
    // Also includes a removed symbol linked only in `base`.
    let base_file = (
        FileSymbols::new(
            LIB.to_owned(),
            vec![
                symbol("Legacy", SymbolKind::Fn, "legacy", 1),
                symbol("caller", SymbolKind::Fn, "caller-v1", 4),
            ],
        )
        .unwrap(),
        FileRefs {
            refs: vec![SymbolRef {
                from: 1,
                kind: RefKind::Calls,
                path: vec!["Legacy".to_owned()],
                on: None,
            }],
            imports: Vec::new(),
            written: Vec::new(),
        },
    );
    let head_file = (
        FileSymbols::new(
            LIB.to_owned(),
            vec![
                symbol("Api", SymbolKind::Trait, "api", 1),
                symbol("ImplFirst", SymbolKind::Impl, "impl-first", 4),
                symbol("CallFirst", SymbolKind::Impl, "call-first", 7),
                symbol("caller", SymbolKind::Fn, "caller-v2", 10),
            ],
        )
        .unwrap(),
        FileRefs {
            // Unsorted refs to exercise edge-index ordering across different
            // `from` nodes and parallel edges on the same pair.
            refs: vec![
                SymbolRef {
                    from: 2,
                    kind: RefKind::Calls,
                    path: vec!["Api".to_owned()],
                    on: None,
                },
                SymbolRef {
                    from: 1,
                    kind: RefKind::Implements,
                    path: vec!["Api".to_owned()],
                    on: None,
                },
                SymbolRef {
                    from: 1,
                    kind: RefKind::Calls,
                    path: vec!["Api".to_owned()],
                    on: None,
                },
                SymbolRef {
                    from: 2,
                    kind: RefKind::Implements,
                    path: vec!["Api".to_owned()],
                    on: None,
                },
            ],
            imports: Vec::new(),
            written: Vec::new(),
        },
    );

    let base = graph(&[base_file]);
    let head = graph(&[head_file]);
    let flow = build_flow(&WalkthroughInput {
        base: &base,
        head: &head,
        files: &[changed(LIB, Status::Changed)],
        held: &[],
    });

    // Same-cohort edges (`Legacy -> caller`, both Core) sort ahead of
    // cross-cohort edges (`Api` in Api -> `CallFirst`/`ImplFirst` in Data),
    // while ties preserve exact `graph.edges()` order (`CallFirst` before
    // `ImplFirst`) and first-seen parallel-edge labels.
    assert_eq!(
        flow["edges"],
        json!([
            {
                "from": "sym:src/lib.rs:Legacy:fn",
                "to": "sym:src/lib.rs:caller:fn",
                "label": "used by",
                "style": "default",
            },
            {
                "from": "sym:src/lib.rs:Api:trait",
                "to": "sym:src/lib.rs:CallFirst:impl",
                "label": "used by",
                "style": "default",
            },
            {
                "from": "sym:src/lib.rs:Api:trait",
                "to": "sym:src/lib.rs:ImplFirst:impl",
                "label": "implemented by",
                "style": "default",
            },
        ])
    );
}

#[test]
fn layout_edges_preserve_deterministic_truncation_past_max_flow_edges() {
    // 14 functions in `src/lib.rs` calling every other function produces
    // 14 * 13 = 182 edges (> MAX_FLOW_EDGES = 128), all within one cohort.
    const COUNT: usize = 14;
    let names: Vec<String> = (0..COUNT).map(|i| format!("f_{i:02}")).collect();
    let records: Vec<SymbolRecord> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            symbol(
                name,
                SymbolKind::Fn,
                name,
                u32::try_from(i * 3 + 1).unwrap(),
            )
        })
        .collect();
    // Deliberately emit edges in reverse `from` order so sorting by graph edge
    // index (not by `NodeId`) is required to match `graph.edges()` order.
    let mut refs = Vec::new();
    for from in (0..COUNT).rev() {
        for (to, target) in names.iter().enumerate() {
            if from != to {
                refs.push(SymbolRef {
                    from: u32::try_from(from).unwrap(),
                    kind: RefKind::Calls,
                    path: vec![target.clone()],
                    on: None,
                });
            }
        }
    }
    let head = graph(&[(
        FileSymbols::new(LIB.to_owned(), records).unwrap(),
        FileRefs {
            refs,
            imports: Vec::new(),
            written: Vec::new(),
        },
    )]);
    let flow = build_flow(&WalkthroughInput {
        base: &graph(&[]),
        head: &head,
        files: &[changed(LIB, Status::Added)],
        held: &[],
    });

    let edges = flow["edges"].as_array().unwrap();
    assert_eq!(edges.len(), MAX_FLOW_EDGES);
    // The first edge in `graph.edges()` is from `f_13` -> `f_00`, so
    // prerequisite `f_00` -> dependent `f_13` must be first.
    assert_eq!(edges[0]["from"], "sym:src/lib.rs:f_00:fn");
    assert_eq!(edges[0]["to"], "sym:src/lib.rs:f_13:fn");
    // Expected dropped count: 182 - 128 = 54.
    let summary = flow["nodes"][0]["body"].as_str().unwrap();
    assert!(summary.contains("54 links not shown."), "{summary}");
}

#[test]
fn build_flow_scales_on_large_synthetic_graph() {
    const FILES: usize = 220;
    const SYMS: usize = 10;
    let make_tree = |changed_body: &str| {
        let mut files = Vec::with_capacity(FILES);
        for f in 0..FILES {
            let path = format!("src/m_{f:03}.rs");
            let mut records = Vec::with_capacity(SYMS);
            let mut refs = Vec::new();
            for s in 0..SYMS {
                let name = format!("fn_{f}_{s}");
                let body = if f < 4 && s < 2 { changed_body } else { "same" };
                records.push(symbol(
                    &name,
                    SymbolKind::Fn,
                    body,
                    u32::try_from(s * 4 + 1).unwrap(),
                ));
                if s + 1 < SYMS {
                    refs.push(SymbolRef {
                        from: u32::try_from(s).unwrap(),
                        kind: RefKind::Calls,
                        path: vec![format!("fn_{f}_{}", s + 1)],
                        on: None,
                    });
                }
            }
            files.push((
                FileSymbols::new(path, records).unwrap(),
                FileRefs {
                    refs,
                    imports: Vec::new(),
                    written: Vec::new(),
                },
            ));
        }
        let inputs: Vec<FileInput<'_>> = files.iter().map(|(s, r)| (s, r)).collect();
        SymbolGraph::build(&inputs)
    };

    let base = make_tree("v1");
    let head = make_tree("v2");
    assert!(head.edges().len() >= 1900);
    let changed_files: Vec<ChangedFile> = (0..4)
        .map(|f| changed(&format!("src/m_{f:03}.rs"), Status::Changed))
        .collect();
    let flow = build_flow(&WalkthroughInput {
        base: &base,
        head: &head,
        files: &changed_files,
        held: &[],
    });

    // 4 files * 2 changed symbols = 8 symbol nodes, with 4 intra-file edges.
    let edges = flow["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 4);
    assert_eq!(flow["nodes"][0]["id"], "summary");
}

/// Every walkthrough opens as a map, a small one too: the map is the review
/// (Ruvi decision 0061).
#[test]
fn a_small_flow_opens_as_a_map() {
    let (base, head, files) = turn();
    let flow = build_flow(&WalkthroughInput {
        base: &base,
        head: &head,
        files: &files,
        held: &[],
    });
    assert_eq!(flow["mode"], "map");
}

/// A symbol's node points at its lines, 0-based, in the old text when the
/// symbol is gone.
#[test]
fn a_symbols_node_points_at_its_lines() {
    let (base, head, files) = turn();
    let flow = build_flow(&WalkthroughInput {
        base: &base,
        head: &head,
        files: &files,
        held: &[],
    });
    let nodes = flow["nodes"].as_array().unwrap();
    let symbols = nodes.iter().filter(|n| {
        n["id"].as_str().unwrap().starts_with("sym:") && n["target"]["kind"] == "review"
    });
    let mut removed = 0;
    for node in symbols {
        let title = node["title"].as_str().unwrap();
        let span = title.rsplit_once("· L").unwrap().1;
        let (start, end) = span.split_once('–').unwrap();
        let line = |text: &str| text.parse::<u64>().unwrap() - 1;
        assert_eq!(node["target"]["line"], line(start), "{title}");
        assert_eq!(node["target"]["endLine"], line(end), "{title}");
        let gone = node["tags"][0] == "removed";
        assert_eq!(node["target"]["side"] == "old", gone, "{title}");
        removed += usize::from(gone);
    }
    assert!(removed > 0);
}

#[test]
fn only_a_sure_link_is_drawn_and_an_unsure_one_is_said() {
    use SymbolKind::{Fn, Method};
    // Both types have a `twin`, so the call of it on an unknown value may be
    // either one.
    let head = graph(&[file(
        STORE,
        &[
            ("A::twin", Method, "a", 1, &[]),
            ("B::twin", Method, "b", 4, &[]),
            ("only", Fn, "c", 7, &[]),
            ("both", Fn, "d", 10, &[".twin", "only"]),
        ],
    )]);
    let flow = build_flow(&WalkthroughInput {
        base: &graph(&[]),
        head: &head,
        files: &[changed(STORE, Status::Added)],
        held: &[],
    });
    let id = |name: &str| format!("sym:{STORE}:{name}");
    assert_eq!(
        flow["edges"],
        json!([{
            "from": id("only:fn"),
            "to": id("both:fn"),
            "label": "used by",
            "style": "default",
        }])
    );
    let body = |name: &str| {
        let nodes = flow["nodes"].as_array().unwrap();
        let found = nodes.iter().find(|node| node["id"] == id(name)).unwrap();
        found["body"].as_str().unwrap().to_owned()
    };
    let both = body("both:fn");
    assert!(
        both.contains("May use A::twin or B::twin: only the name says so."),
        "{both}"
    );
    let twin = body("A::twin:method");
    assert!(twin.contains("Used by 1 symbol, 1 not for sure."), "{twin}");
    let only = body("only:fn");
    assert!(only.contains("Used by 1 symbol."), "{only}");
}
