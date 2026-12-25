use super::ast1::Ast1Hasher;
use super::join_check::{
    JoinSide, MarkedSymbol, SymbolCheckOutcome, SymbolHoldReason, check_joined_symbols,
    check_parsed_symbols,
};
use super::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use crate::memory::anchor::TaggedHash;

fn ast_hash(tag: &str) -> TaggedHash {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(tag).unwrap();
    hasher.finish().unwrap()
}

fn sym(qualname: &str, kind: SymbolKind, tag: &str, line: u32) -> SymbolRecord {
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind,
        hash: ast_hash(tag),
        lines: LineSpan {
            start: line,
            end: line,
        },
    }
}

fn file(records: Vec<SymbolRecord>) -> FileSymbols {
    FileSymbols::new("src/lib.rs".to_owned(), records).unwrap()
}

#[test]
fn clean_when_sides_change_disjoint_symbols() {
    let base = file(vec![
        sym("alpha", SymbolKind::Fn, "a0", 1),
        sym("beta", SymbolKind::Fn, "b0", 5),
        sym("gamma", SymbolKind::Fn, "g0", 9),
    ]);
    let current = file(vec![
        sym("alpha", SymbolKind::Fn, "a1", 1),
        sym("beta", SymbolKind::Fn, "b0", 5),
        sym("gamma", SymbolKind::Fn, "g0", 9),
    ]);
    let other = file(vec![
        sym("alpha", SymbolKind::Fn, "a0", 1),
        sym("beta", SymbolKind::Fn, "b1", 5),
        sym("gamma", SymbolKind::Fn, "g0", 9),
    ]);
    let joined = file(vec![
        sym("alpha", SymbolKind::Fn, "a1", 1),
        sym("beta", SymbolKind::Fn, "b1", 5),
        sym("gamma", SymbolKind::Fn, "g0", 9),
    ]);

    assert_eq!(
        check_joined_symbols(&base, &current, &other, &joined),
        SymbolCheckOutcome::Clean
    );
}

#[test]
fn clean_when_sides_add_and_remove_distinct_symbols() {
    let base = file(vec![
        sym("keep", SymbolKind::Fn, "k0", 1),
        sym("drop_cur", SymbolKind::Fn, "dc0", 5),
        sym("drop_oth", SymbolKind::Fn, "do0", 9),
    ]);
    let current = file(vec![
        sym("keep", SymbolKind::Fn, "k0", 1),
        sym("drop_oth", SymbolKind::Fn, "do0", 9),
        sym("add_cur", SymbolKind::Fn, "ac1", 15),
    ]);
    let other = file(vec![
        sym("keep", SymbolKind::Fn, "k0", 1),
        sym("drop_cur", SymbolKind::Fn, "dc0", 5),
        sym("add_oth", SymbolKind::Fn, "ao1", 15),
    ]);
    let joined = file(vec![
        sym("keep", SymbolKind::Fn, "k0", 1),
        sym("add_cur", SymbolKind::Fn, "ac1", 10),
        sym("add_oth", SymbolKind::Fn, "ao1", 15),
    ]);

    assert_eq!(
        check_joined_symbols(&base, &current, &other, &joined),
        SymbolCheckOutcome::Clean
    );
}

#[test]
fn comment_only_edits_keep_ast1_hash_and_stay_clean() {
    // Line numbers shifted due to inserted comments, but ast1 hashes match base.
    let base = file(vec![sym("alpha", SymbolKind::Fn, "a0", 1)]);
    let current = file(vec![sym("alpha", SymbolKind::Fn, "a0", 3)]);
    let other = file(vec![sym("alpha", SymbolKind::Fn, "a0", 4)]);
    let joined = file(vec![sym("alpha", SymbolKind::Fn, "a0", 6)]);

    assert_eq!(
        check_joined_symbols(&base, &current, &other, &joined),
        SymbolCheckOutcome::Clean
    );
}

#[test]
fn empty_symbol_lists_are_clean() {
    let empty = file(Vec::new());
    assert_eq!(
        check_joined_symbols(&empty, &empty, &empty, &empty),
        SymbolCheckOutcome::Clean
    );
}

#[test]
fn same_function_edited_on_both_sides_is_marked_and_sorted() {
    let base = file(vec![
        sym("zeta", SymbolKind::Fn, "z0", 1),
        sym("alpha", SymbolKind::Fn, "a0", 10),
        sym("alpha", SymbolKind::Struct, "as0", 20),
    ]);
    let current = file(vec![
        sym("zeta", SymbolKind::Fn, "z1", 1),
        sym("alpha", SymbolKind::Fn, "a1", 10),
        sym("alpha", SymbolKind::Struct, "as1", 20),
    ]);
    let other = file(vec![
        sym("zeta", SymbolKind::Fn, "z2", 1),
        sym("alpha", SymbolKind::Fn, "a2", 10),
        sym("alpha", SymbolKind::Struct, "as2", 20),
    ]);
    let joined = file(vec![
        sym("zeta", SymbolKind::Fn, "z3", 1),
        sym("alpha", SymbolKind::Fn, "a3", 10),
        sym("alpha", SymbolKind::Struct, "as3", 20),
    ]);

    assert_eq!(
        check_joined_symbols(&base, &current, &other, &joined),
        SymbolCheckOutcome::Marked {
            both_sides: vec![
                MarkedSymbol {
                    qualname: "alpha".to_owned(),
                    kind: SymbolKind::Fn,
                },
                MarkedSymbol {
                    qualname: "alpha".to_owned(),
                    kind: SymbolKind::Struct,
                },
                MarkedSymbol {
                    qualname: "zeta".to_owned(),
                    kind: SymbolKind::Fn,
                },
            ],
        }
    );
}

#[test]
fn identical_edit_on_both_sides_is_marked_when_joined_matches() {
    let base = file(vec![sym("work", SymbolKind::Fn, "w0", 1)]);
    let current = file(vec![sym("work", SymbolKind::Fn, "w1", 1)]);
    let other = file(vec![sym("work", SymbolKind::Fn, "w1", 1)]);
    let joined = file(vec![sym("work", SymbolKind::Fn, "w1", 1)]);

    assert_eq!(
        check_joined_symbols(&base, &current, &other, &joined),
        SymbolCheckOutcome::Marked {
            both_sides: vec![MarkedSymbol {
                qualname: "work".to_owned(),
                kind: SymbolKind::Fn,
            }],
        }
    );
}

#[test]
fn identical_edit_on_both_sides_holds_if_joined_diverges() {
    let base = file(vec![sym("work", SymbolKind::Fn, "w0", 1)]);
    let current = file(vec![sym("work", SymbolKind::Fn, "w1", 1)]);
    let other = file(vec![sym("work", SymbolKind::Fn, "w1", 1)]);
    let joined = file(vec![sym("work", SymbolKind::Fn, "w_corrupt", 1)]);

    assert_eq!(
        check_joined_symbols(&base, &current, &other, &joined),
        SymbolCheckOutcome::Hold(SymbolHoldReason::HashMismatch {
            qualname: "work".to_owned(),
            kind: SymbolKind::Fn,
        })
    );
}

#[test]
fn both_sides_edited_symbol_missing_from_joined_holds() {
    let base = file(vec![sym("work", SymbolKind::Fn, "w0", 1)]);
    let current = file(vec![sym("work", SymbolKind::Fn, "w1", 1)]);
    let other = file(vec![sym("work", SymbolKind::Fn, "w2", 1)]);
    let joined = file(Vec::new());

    assert_eq!(
        check_joined_symbols(&base, &current, &other, &joined),
        SymbolCheckOutcome::Hold(SymbolHoldReason::HashMismatch {
            qualname: "work".to_owned(),
            kind: SymbolKind::Fn,
        })
    );
}

#[test]
fn holds_when_unchanged_symbol_changes_in_joined() {
    let base = file(vec![sym("steady", SymbolKind::Fn, "s0", 1)]);
    let joined = file(vec![sym("steady", SymbolKind::Fn, "s_corrupt", 1)]);

    assert_eq!(
        check_joined_symbols(&base, &base, &base, &joined),
        SymbolCheckOutcome::Hold(SymbolHoldReason::HashMismatch {
            qualname: "steady".to_owned(),
            kind: SymbolKind::Fn,
        })
    );
}

#[test]
fn holds_when_single_side_edited_symbol_mismatches_in_joined() {
    let base = file(vec![
        sym("cur_only", SymbolKind::Fn, "c0", 1),
        sym("oth_only", SymbolKind::Fn, "o0", 5),
    ]);
    let current = file(vec![
        sym("cur_only", SymbolKind::Fn, "c1", 1),
        sym("oth_only", SymbolKind::Fn, "o0", 5),
    ]);
    let other = file(vec![
        sym("cur_only", SymbolKind::Fn, "c0", 1),
        sym("oth_only", SymbolKind::Fn, "o1", 5),
    ]);

    let bad_cur = file(vec![
        sym("cur_only", SymbolKind::Fn, "c_wrong", 1),
        sym("oth_only", SymbolKind::Fn, "o1", 5),
    ]);
    assert_eq!(
        check_joined_symbols(&base, &current, &other, &bad_cur),
        SymbolCheckOutcome::Hold(SymbolHoldReason::HashMismatch {
            qualname: "cur_only".to_owned(),
            kind: SymbolKind::Fn,
        })
    );

    let bad_oth = file(vec![
        sym("cur_only", SymbolKind::Fn, "c1", 1),
        sym("oth_only", SymbolKind::Fn, "o_wrong", 5),
    ]);
    assert_eq!(
        check_joined_symbols(&base, &current, &other, &bad_oth),
        SymbolCheckOutcome::Hold(SymbolHoldReason::HashMismatch {
            qualname: "oth_only".to_owned(),
            kind: SymbolKind::Fn,
        })
    );
}

#[test]
fn holds_when_joined_introduces_phantom_symbol() {
    let base = file(vec![sym("a", SymbolKind::Fn, "a0", 1)]);
    let joined = file(vec![
        sym("a", SymbolKind::Fn, "a0", 1),
        sym("phantom", SymbolKind::Fn, "p1", 5),
    ]);

    assert_eq!(
        check_joined_symbols(&base, &base, &base, &joined),
        SymbolCheckOutcome::Hold(SymbolHoldReason::HashMismatch {
            qualname: "phantom".to_owned(),
            kind: SymbolKind::Fn,
        })
    );
}

#[test]
fn delete_vs_modify_conflict_holds_in_both_directions() {
    let base = file(vec![sym("legacy", SymbolKind::Fn, "l0", 1)]);
    let deleted = file(Vec::new());
    let modified = file(vec![sym("legacy", SymbolKind::Fn, "l1", 1)]);

    assert_eq!(
        check_joined_symbols(&base, &deleted, &modified, &modified),
        SymbolCheckOutcome::Hold(SymbolHoldReason::DeleteModifyConflict {
            qualname: "legacy".to_owned(),
            kind: SymbolKind::Fn,
        })
    );
    assert_eq!(
        check_joined_symbols(&base, &modified, &deleted, &modified),
        SymbolCheckOutcome::Hold(SymbolHoldReason::DeleteModifyConflict {
            qualname: "legacy".to_owned(),
            kind: SymbolKind::Fn,
        })
    );
}

#[test]
fn both_sides_delete_symbol_is_clean_only_when_absent_from_joined() {
    let base = file(vec![sym("legacy", SymbolKind::Fn, "l0", 1)]);
    let empty = file(Vec::new());

    assert_eq!(
        check_joined_symbols(&base, &empty, &empty, &empty),
        SymbolCheckOutcome::Clean
    );
    assert_eq!(
        check_joined_symbols(&base, &empty, &empty, &base),
        SymbolCheckOutcome::Hold(SymbolHoldReason::HashMismatch {
            qualname: "legacy".to_owned(),
            kind: SymbolKind::Fn,
        })
    );
}

#[test]
fn same_qualname_with_distinct_kinds_is_not_ambiguous() {
    let f = file(vec![
        sym("Store", SymbolKind::Struct, "s0", 1),
        sym("Store", SymbolKind::Impl, "i0", 5),
    ]);
    assert_eq!(
        check_joined_symbols(&f, &f, &f, &f),
        SymbolCheckOutcome::Clean
    );
}

#[test]
fn ambiguous_cfg_duplicate_symbols_hold_reporting_side() {
    let clean = file(vec![sym("platform", SymbolKind::Fn, "p0", 1)]);
    let dup = file(vec![
        sym("platform", SymbolKind::Fn, "p_linux", 1),
        sym("platform", SymbolKind::Fn, "p_macos", 5),
    ]);

    for (side, b, c, o, j) in [
        (JoinSide::Base, &dup, &clean, &clean, &clean),
        (JoinSide::Current, &clean, &dup, &clean, &clean),
        (JoinSide::Other, &clean, &clean, &dup, &clean),
        (JoinSide::Joined, &clean, &clean, &clean, &dup),
    ] {
        assert_eq!(
            check_joined_symbols(b, c, o, j),
            SymbolCheckOutcome::Hold(SymbolHoldReason::AmbiguousSymbol {
                side,
                qualname: "platform".to_owned(),
                kind: SymbolKind::Fn,
            })
        );
    }
}

#[test]
fn parse_failure_on_any_side_holds_reporting_exact_side() {
    let ok = file(vec![sym("ok", SymbolKind::Fn, "ok0", 1)]);

    assert_eq!(
        check_parsed_symbols(None, Some(&ok), Some(&ok), Some(&ok)),
        SymbolCheckOutcome::Hold(SymbolHoldReason::ParseFailed {
            side: JoinSide::Base,
        })
    );
    assert_eq!(
        check_parsed_symbols(Some(&ok), None, Some(&ok), Some(&ok)),
        SymbolCheckOutcome::Hold(SymbolHoldReason::ParseFailed {
            side: JoinSide::Current,
        })
    );
    assert_eq!(
        check_parsed_symbols(Some(&ok), Some(&ok), None, Some(&ok)),
        SymbolCheckOutcome::Hold(SymbolHoldReason::ParseFailed {
            side: JoinSide::Other,
        })
    );
    assert_eq!(
        check_parsed_symbols(Some(&ok), Some(&ok), Some(&ok), None),
        SymbolCheckOutcome::Hold(SymbolHoldReason::ParseFailed {
            side: JoinSide::Joined,
        })
    );
    assert_eq!(
        check_parsed_symbols(Some(&ok), Some(&ok), Some(&ok), Some(&ok)),
        SymbolCheckOutcome::Clean
    );
}

#[test]
fn outcome_and_reasons_roundtrip_json() {
    let cases = [
        SymbolCheckOutcome::Clean,
        SymbolCheckOutcome::Marked {
            both_sides: vec![MarkedSymbol {
                qualname: "Store::save".to_owned(),
                kind: SymbolKind::Method,
            }],
        },
        SymbolCheckOutcome::Hold(SymbolHoldReason::ParseFailed {
            side: JoinSide::Joined,
        }),
        SymbolCheckOutcome::Hold(SymbolHoldReason::AmbiguousSymbol {
            side: JoinSide::Current,
            qualname: "platform".to_owned(),
            kind: SymbolKind::Fn,
        }),
        SymbolCheckOutcome::Hold(SymbolHoldReason::HashMismatch {
            qualname: "mid".to_owned(),
            kind: SymbolKind::Fn,
        }),
        SymbolCheckOutcome::Hold(SymbolHoldReason::DeleteModifyConflict {
            qualname: "legacy".to_owned(),
            kind: SymbolKind::Fn,
        }),
    ];
    for outcome in cases {
        let encoded = serde_json::to_string(&outcome).unwrap();
        let decoded: SymbolCheckOutcome = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, outcome);
    }
    assert_eq!(JoinSide::Base.to_string(), "base");
    assert_eq!(JoinSide::Current.to_string(), "current");
    assert_eq!(JoinSide::Other.to_string(), "other");
    assert_eq!(JoinSide::Joined.to_string(), "joined");
}
