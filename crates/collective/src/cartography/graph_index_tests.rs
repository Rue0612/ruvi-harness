//! Parity and scaling regression tests for `SymbolGraph`'s symbol and
//! outgoing-edge indexes.

use std::collections::{BTreeMap, HashMap, VecDeque};

use super::super::graph::{Edge, EdgeKind, FileInput, NodeId, SymbolGraph};
use super::super::refs::{FileRefs, RefKind};
use super::super::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use super::{LIB, build, hash, reference, symbols, tree};

fn linear_find(graph: &SymbolGraph, path: &str, qualname: &str) -> Vec<NodeId> {
    let Some(file) = graph.files().iter().position(|file| file.path == path) else {
        return Vec::new();
    };
    graph.files()[file]
        .symbols
        .iter()
        .enumerate()
        .filter(|(_, symbol)| symbol.qualname == qualname)
        .map(|(symbol, _)| NodeId {
            file: u32::try_from(file).unwrap(),
            symbol: u32::try_from(symbol).unwrap(),
        })
        .collect()
}

fn linear_called_from(graph: &SymbolGraph, roots: &[NodeId]) -> BTreeMap<NodeId, bool> {
    let mut outgoing: HashMap<NodeId, Vec<&Edge>> = HashMap::new();
    for edge in graph.edges().iter().filter(|e| e.kind == EdgeKind::Calls) {
        outgoing.entry(edge.from).or_default().push(edge);
    }
    let mut reached: BTreeMap<NodeId, bool> = roots.iter().map(|node| (*node, true)).collect();
    for certain in [true, false] {
        let mut queue: VecDeque<NodeId> = reached.keys().copied().collect();
        while let Some(node) = queue.pop_front() {
            for edge in outgoing.get(&node).into_iter().flatten() {
                if (certain && edge.ambiguous) || reached.contains_key(&edge.to) {
                    continue;
                }
                reached.insert(edge.to, certain);
                queue.push_back(edge.to);
            }
        }
    }
    reached
}

#[test]
fn find_keeps_first_file_on_duplicate_paths() {
    let files = [
        (
            symbols(
                LIB,
                &[
                    ("alpha", SymbolKind::Fn, "a1"),
                    ("shared", SymbolKind::Fn, "s1"),
                ],
            ),
            FileRefs::default(),
        ),
        (
            symbols(
                LIB,
                &[
                    ("shared", SymbolKind::Fn, "s2"),
                    ("beta", SymbolKind::Fn, "b2"),
                ],
            ),
            FileRefs::default(),
        ),
        (
            FileSymbols::new("crates/app/src/empty.rs".to_owned(), Vec::new()).unwrap(),
            FileRefs::default(),
        ),
        (
            symbols(
                "crates/app/src/empty.rs",
                &[("hidden", SymbolKind::Fn, "h")],
            ),
            FileRefs::default(),
        ),
    ];
    let graph = build(&files);

    for (path, qualname) in [
        (LIB, "alpha"),
        (LIB, "shared"),
        (LIB, "beta"),
        ("crates/app/src/empty.rs", "hidden"),
        ("crates/app/src/missing.rs", "alpha"),
    ] {
        assert_eq!(
            graph.find(path, qualname),
            linear_find(&graph, path, qualname),
            "mismatch for ({path}, {qualname})"
        );
    }
    assert_eq!(
        graph.find(LIB, "shared"),
        vec![NodeId { file: 0, symbol: 1 }]
    );
    assert_eq!(graph.find(LIB, "beta"), Vec::new());
    assert_eq!(graph.find("crates/app/src/empty.rs", "hidden"), Vec::new());

    for path in [LIB, "crates/app/src/empty.rs", "crates/app/src/missing.rs"] {
        let expected = graph.files().iter().find(|file| file.path == path);
        let actual = graph.file(path);
        assert_eq!(
            actual.map(|file| (&file.path, &file.symbols)),
            expected.map(|file| (&file.path, &file.symbols)),
            "file lookup mismatch for {path}"
        );
    }
    assert_eq!(graph.file(LIB).unwrap().symbols.len(), 2);
    assert_eq!(graph.file("crates/app/src/empty.rs").unwrap().symbols, []);
    assert!(graph.file("crates/app/src/missing.rs").is_none());
}

#[test]
fn find_preserves_ascending_order_for_cfg_and_impl_symbols() {
    let files = [(
        symbols(
            LIB,
            &[
                ("Widget", SymbolKind::Struct, "w-struct"),
                ("platform", SymbolKind::Fn, "cfg-unix"),
                ("Widget", SymbolKind::Impl, "w-impl-1"),
                ("platform", SymbolKind::Fn, "cfg-windows"),
                ("Widget", SymbolKind::Impl, "w-impl-2"),
                ("platform", SymbolKind::Fn, "cfg-wasm"),
            ],
        ),
        FileRefs::default(),
    )];
    let graph = build(&files);

    for name in ["Widget", "platform", "missing"] {
        let found = graph.find(LIB, name);
        assert_eq!(found, linear_find(&graph, LIB, name));
        assert!(found.windows(2).all(|w| w[0].symbol < w[1].symbol));
    }
    assert_eq!(
        graph.find(LIB, "Widget"),
        vec![
            NodeId { file: 0, symbol: 0 },
            NodeId { file: 0, symbol: 2 },
            NodeId { file: 0, symbol: 4 },
        ]
    );
    assert_eq!(
        graph.find(LIB, "platform"),
        vec![
            NodeId { file: 0, symbol: 1 },
            NodeId { file: 0, symbol: 3 },
            NodeId { file: 0, symbol: 5 },
        ]
    );
}

#[test]
fn outgoing_and_outgoing_indexed_match_edges_slice() {
    let graph = build(&tree());
    for node in graph.nodes() {
        let expected_indexed: Vec<(usize, Edge)> = graph
            .edges()
            .iter()
            .enumerate()
            .filter(|(_, edge)| edge.from == node)
            .map(|(index, edge)| (index, *edge))
            .collect();
        let actual_indexed: Vec<(usize, Edge)> = graph
            .outgoing_indexed(node)
            .map(|(index, edge)| (index, *edge))
            .collect();
        assert_eq!(actual_indexed, expected_indexed);

        let expected: Vec<Edge> = expected_indexed.iter().map(|(_, edge)| *edge).collect();
        let actual: Vec<Edge> = graph.outgoing(node).copied().collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn indexed_find_and_called_from_match_linear_on_large_graph() {
    const FILES: usize = 250;
    const SYMBOLS_PER_FILE: usize = 8;
    let body = hash("body");
    let mut files = Vec::with_capacity(FILES);
    for f in 0..FILES {
        let path = format!("crates/app/src/m_{f:03}.rs");
        let mut records = Vec::with_capacity(SYMBOLS_PER_FILE);
        let mut refs = Vec::new();
        for s in 0..SYMBOLS_PER_FILE {
            records.push(SymbolRecord {
                qualname: format!("fn_{f}_{s}"),
                kind: SymbolKind::Fn,
                hash: body.clone(),
                lines: LineSpan { start: 1, end: 1 },
            });
            let from = u32::try_from(s).unwrap();
            if s + 1 < SYMBOLS_PER_FILE {
                refs.push(reference(
                    from,
                    RefKind::Calls,
                    &[&format!("fn_{f}_{}", s + 1)],
                ));
            }
            if f + 1 < FILES && s == SYMBOLS_PER_FILE - 1 {
                refs.push(reference(
                    from,
                    RefKind::Calls,
                    &[
                        "crate",
                        &format!("m_{:03}", f + 1),
                        &format!("fn_{}_0", f + 1),
                    ],
                ));
            }
            if s == 0 && f > 0 {
                refs.push(reference(
                    from,
                    RefKind::ReferencesType,
                    &[
                        "crate",
                        &format!("m_{:03}", f - 1),
                        &format!("fn_{}_0", f - 1),
                    ],
                ));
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
    let graph = SymbolGraph::build(&inputs);
    assert!(graph.edges().len() >= 2000);

    for f in (0..FILES).step_by(17) {
        let path = format!("crates/app/src/m_{f:03}.rs");
        let name = format!("fn_{f}_3");
        assert_eq!(graph.find(&path, &name), linear_find(&graph, &path, &name));
    }

    let roots = vec![
        graph.find("crates/app/src/m_000.rs", "fn_0_0")[0],
        graph.find("crates/app/src/m_120.rs", "fn_120_2")[0],
    ];
    assert_eq!(
        graph.called_from(&roots),
        linear_called_from(&graph, &roots)
    );
}
