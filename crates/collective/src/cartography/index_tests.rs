//! Regression tests for scoped multi-tier name index and pre-indexed imports.

use super::ambient::Ambient;
use super::graph::{Coverage, EdgeKind, MAX_CANDIDATES};
use super::graph_tests::{build, hash, import, node, reference, symbols, targets};
use super::refs::{FileRefs, RefKind};
use super::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};

#[test]
fn bounded_scan_and_crate_precedence_above_max_candidates() {
    // Verifies crate precedence when global matches exceed MAX_CANDIDATES,
    // exact MAX_CANDIDATES boundary, and bounded cutoff above MAX_CANDIDATES.
    let empty = FileRefs::default;
    let alpha_defs = "crates/alpha/src/defs.rs";
    let alpha_call = "crates/alpha/src/call.rs";
    let beta_defs = "crates/beta/src/defs.rs";
    let beta_call = "crates/beta/src/call.rs";
    let gamma_call = "crates/gamma/src/call.rs";
    let delta_defs = "crates/delta/src/defs.rs";
    let delta_call = "crates/delta/src/call.rs";

    let beta_syms: Vec<SymbolRecord> = (0..=MAX_CANDIDATES + 4)
        .map(|i| SymbolRecord {
            qualname: format!("B{i}::new"),
            kind: SymbolKind::Method,
            hash: hash("b"),
            lines: LineSpan { start: 1, end: 1 },
        })
        .collect();
    let delta_syms: Vec<SymbolRecord> = (0..MAX_CANDIDATES)
        .map(|i| SymbolRecord {
            qualname: format!("D{i}::make"),
            kind: SymbolKind::Method,
            hash: hash("d"),
            lines: LineSpan { start: 1, end: 1 },
        })
        .collect();

    let files = vec![
        (
            symbols(
                alpha_defs,
                &[
                    ("A1::new", SymbolKind::Method, "a1"),
                    ("A2::new", SymbolKind::Method, "a2"),
                ],
            ),
            empty(),
        ),
        (
            symbols(alpha_call, &[("run_a", SymbolKind::Fn, "ra")]),
            FileRefs {
                refs: vec![reference(0, RefKind::Calls, &["new"])],
                imports: Vec::new(),
            },
        ),
        (
            FileSymbols::new(beta_defs.to_owned(), beta_syms).unwrap(),
            empty(),
        ),
        (
            symbols(beta_call, &[("run_b", SymbolKind::Fn, "rb")]),
            FileRefs {
                refs: vec![reference(0, RefKind::Calls, &["new"])],
                imports: Vec::new(),
            },
        ),
        (
            symbols(gamma_call, &[("run_c", SymbolKind::Fn, "rc")]),
            FileRefs {
                refs: vec![reference(0, RefKind::Calls, &["new"])],
                imports: Vec::new(),
            },
        ),
        (
            FileSymbols::new(delta_defs.to_owned(), delta_syms).unwrap(),
            empty(),
        ),
        (
            symbols(delta_call, &[("run_d", SymbolKind::Fn, "rd")]),
            FileRefs {
                refs: vec![reference(0, RefKind::Calls, &["make"])],
                imports: Vec::new(),
            },
        ),
    ];

    let graph = build(&files);
    assert_eq!(
        targets(&graph, node(&graph, alpha_call, "run_a"), EdgeKind::Calls),
        vec![
            (format!("{alpha_defs}:A1::new"), true),
            (format!("{alpha_defs}:A2::new"), true),
        ]
    );
    assert_eq!(
        targets(&graph, node(&graph, beta_call, "run_b"), EdgeKind::Calls),
        vec![]
    );
    assert_eq!(
        targets(&graph, node(&graph, gamma_call, "run_c"), EdgeKind::Calls),
        vec![]
    );
    assert_eq!(
        targets(&graph, node(&graph, delta_call, "run_d"), EdgeKind::Calls).len(),
        MAX_CANDIDATES
    );
    assert_eq!(
        graph.coverage(),
        Coverage {
            resolved: 0,
            ambiguous: 2,
            unresolved: 2,
        }
    );
}

#[test]
fn scoped_imports_preserve_first_match_and_ambient_detection() {
    // Verifies pre-indexed imports keep declaration-order precedence, isolate
    // inline module scopes, and drive ambient checks through named/glob uses.
    const CALLER: &str = "crates/app/src/caller.rs";
    const FIRST: &str = "crates/first/src/lib.rs";
    const SECOND: &str = "crates/second/src/lib.rs";
    let files = vec![
        (
            symbols(FIRST, &[("Target", SymbolKind::Struct, "t1")]),
            FileRefs::default(),
        ),
        (
            symbols(SECOND, &[("Target", SymbolKind::Struct, "t2")]),
            FileRefs::default(),
        ),
        (
            symbols(
                CALLER,
                &[
                    ("top", SymbolKind::Fn, "top"),
                    ("inner", SymbolKind::Mod, "inner"),
                    ("inner::sub", SymbolKind::Fn, "sub"),
                ],
            ),
            FileRefs {
                refs: vec![
                    reference(0, RefKind::ReferencesType, &["Alias"]),
                    reference(0, RefKind::Calls, &["Cmd", "new"]),
                    reference(2, RefKind::ReferencesType, &["Alias"]),
                    reference(2, RefKind::Calls, &["TcpStream", "connect"]),
                ],
                imports: vec![
                    import("", "Alias", &["first", "Target"]),
                    import("inner", "Alias", &["second", "Target"]),
                    import("", "Cmd", &["tokio", "process", "Command"]),
                    import("inner", "", &["std", "net"]),
                ],
            },
        ),
    ];
    let graph = build(&files);
    let top = node(&graph, CALLER, "top");
    let sub = node(&graph, CALLER, "inner::sub");
    assert_eq!(
        targets(&graph, top, EdgeKind::ReferencesType),
        vec![(format!("{FIRST}:Target"), false)]
    );
    assert_eq!(
        targets(&graph, sub, EdgeKind::ReferencesType),
        vec![(format!("{FIRST}:Target"), false)]
    );
    assert_eq!(
        graph.ambient(top).collect::<Vec<_>>(),
        vec![Ambient::Process]
    );
    assert_eq!(
        graph.ambient(sub).collect::<Vec<_>>(),
        vec![Ambient::Network]
    );
}
