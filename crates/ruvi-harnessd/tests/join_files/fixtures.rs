//! Realistic conflict and symbol-check fixture suite shared by the local and
//! confined `bwrap` integration tests in `tests/join_files.rs`.

use std::fmt::Write as _;

use collective::cartography::symbol::SymbolKind;
use ruvi_harnessd::join::{
    FileSides, HoldReason, JoinOutcome, JoinSide, LineMerger, MarkedSymbol, SymbolHoldReason,
    SymbolParser, join_file, join_file_default,
};

fn join_texts(
    path: &str,
    base: &str,
    current: &str,
    other: &str,
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
) -> JoinOutcome {
    join_file_default(
        FileSides {
            path,
            base: Some(base.as_bytes()),
            current: Some(current.as_bytes()),
            other: Some(other.as_bytes()),
        },
        merger,
        parser,
    )
    .expect("join should return an outcome")
}

fn assert_disjoint_and_same_fn_fixtures(merger: &dyn LineMerger, parser: &dyn SymbolParser) {
    // 1. Disjoint Rust functions join cleanly with zero markings.
    let base = "pub fn parse_header(raw: &str) -> &str {\n    raw.trim()\n}\n\npub fn validate_size(len: usize) -> bool {\n    len <= 1024\n}\n\npub fn format_footer(code: u32) -> String {\n    format!(\"code={code}\")\n}\n";
    let cur = base.replace("raw.trim()", "raw.trim_start()");
    let oth = base.replace("code={code}", "status={code}");
    let JoinOutcome::Joined { text, both_sides } =
        join_texts("src/codec.rs", base, &cur, &oth, merger, parser)
    else {
        panic!("expected clean disjoint join");
    };
    assert_eq!(both_sides, Vec::new());
    assert!(text.contains("raw.trim_start()") && text.contains("status={code}"));

    // 2. Same Rust function edited on different lines -> joined AND marked.
    let pipe = "pub fn process(input: i32) -> i32 {\n    let step1 = input + 1;\n    let step2 = step1 * 2;\n    let step3 = step2 + 3;\n    let step4 = step3 - 4;\n    step4\n}\n";
    let pipe_cur = pipe.replace("input + 1", "input.saturating_add(10)");
    let pipe_oth = pipe.replace("step4\n", "step4.max(0)\n");
    let expected_mark = vec![MarkedSymbol {
        qualname: "process".to_owned(),
        kind: SymbolKind::Fn,
    }];
    let JoinOutcome::Joined { text, both_sides } = join_texts(
        "src/pipeline.rs",
        pipe,
        &pipe_cur,
        &pipe_oth,
        merger,
        parser,
    ) else {
        panic!("expected marked join");
    };
    assert!(text.contains("saturating_add(10)") && text.contains("step4.max(0)"));
    assert_eq!(both_sides, expected_mark);

    // 3. Identical edits on both sides still mark the function.
    assert_eq!(
        join_texts(
            "src/pipeline.rs",
            pipe,
            &pipe_cur,
            &pipe_cur,
            merger,
            parser
        ),
        JoinOutcome::Joined {
            text: pipe_cur,
            both_sides: expected_mark,
        }
    );
}

fn assert_conflict_and_mismerge_fixtures(merger: &dyn LineMerger, parser: &dyn SymbolParser) {
    // 1. Overlapping line conflict -> LineConflict.
    let base = "pub fn compute(x: i32) -> i32 {\n    x + 1\n}\n";
    let cur = "pub fn compute(x: i32) -> i32 {\n    x + 2\n}\n";
    let oth = "pub fn compute(x: i32) -> i32 {\n    x + 3\n}\n";
    assert_eq!(
        join_texts("src/math.rs", base, cur, oth, merger, parser),
        JoinOutcome::Held(HoldReason::LineConflict)
    );

    // 2. Real git merge-file exit-0 semantic mismerge:
    // `current` splits `alpha` into `alpha` + new `mid`; `other` edits `let d = 4;`
    // inside `alpha`. Line merge exits 0 with valid Rust, leaking `other`'s edit
    // into `mid` (which only `current` created) -> HashMismatch holds the file.
    let split_base = "pub fn alpha() -> i32 {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    let d = 4;\n    let e = 5;\n    let f = 6;\n    a + b + c + d + e + f\n}\n";
    let split_cur = "pub fn alpha() -> i32 {\n    let a = 1;\n    a\n}\n\npub fn mid() -> i32 {\n    let b = 2;\n    let c = 3;\n    let d = 4;\n    let e = 5;\n    let f = 6;\n    b + c + d + e + f\n}\n";
    let split_oth = split_base.replace("let d = 4;", "let d = 40;");
    assert_eq!(
        join_texts(
            "src/split.rs",
            split_base,
            split_cur,
            &split_oth,
            merger,
            parser
        ),
        JoinOutcome::Held(HoldReason::SymbolCheck(SymbolHoldReason::HashMismatch {
            qualname: "mid".to_owned(),
            kind: SymbolKind::Fn,
        }))
    );

    // 3. Real git merge-file exit-0 producing broken Rust syntax (`{ ... } else { ... }`):
    // base, current, and other all parse cleanly, while joined fails -> ParseFailed(Joined).
    let if_base = "pub fn decide(flag: bool) {\n    if flag {\n        let _a = 1;\n        let _b = 2;\n        let _c = 3;\n        let _d = 4;\n    }\n}\n";
    let if_cur = if_base.replace("    }\n}", "    } else {\n        let _e = 5;\n    }\n}");
    let if_oth = if_base.replace("    if flag {", "    let _ = flag;\n    {");
    assert_eq!(
        join_texts("src/decide.rs", if_base, &if_cur, &if_oth, merger, parser),
        JoinOutcome::Held(HoldReason::SymbolCheck(SymbolHoldReason::ParseFailed {
            side: JoinSide::Joined,
        }))
    );
}

fn assert_125_conflict_fixture(merger: &dyn LineMerger, parser: &dyn SymbolParser) {
    // Real git merge-file exits with status 125 (colliding with SANDBOX_FAILURE_EXIT)
    // when a file has exactly 125 separated conflicting hunks; must hold as LineConflict.
    let mut base = String::new();
    let mut cur = String::new();
    let mut oth = String::new();
    for idx in 0..125_u32 {
        for ctx in 0..10_u32 {
            let _ = writeln!(base, "// block {idx} context {ctx}");
            let _ = writeln!(cur, "// block {idx} context {ctx}");
            let _ = writeln!(oth, "// block {idx} context {ctx}");
        }
        let _ = writeln!(base, "pub const C_{idx}: u32 = 0;");
        let _ = writeln!(cur, "pub const C_{idx}: u32 = 1;");
        let _ = writeln!(oth, "pub const C_{idx}: u32 = 2;");
    }
    assert_eq!(
        join_texts("src/many_conflicts.rs", &base, &cur, &oth, merger, parser),
        JoinOutcome::Held(HoldReason::LineConflict)
    );
}

fn assert_impl_method_fixtures(merger: &dyn LineMerger, parser: &dyn SymbolParser) {
    let base = concat!(
        "pub struct Store {\n",
        "    count: u32,\n",
        "}\n\n",
        "impl Store {\n",
        "    pub fn save(&self) -> u32 {\n",
        "        let step1 = self.count + 1;\n",
        "        let step2 = step1 * 2;\n",
        "        let step3 = step2 + 3;\n",
        "        let step4 = step3 + 4;\n",
        "        step4\n",
        "    }\n\n",
        "    pub fn load(&self) -> u32 {\n",
        "        self.count\n",
        "    }\n",
        "}\n",
    );

    // 1. Disjoint methods in one `impl` block: each method verifies cleanly and
    // the enclosing `impl` container is marked in `both_sides`.
    let disjoint_cur = base.replace("self.count + 1", "self.count + 10");
    let disjoint_oth = base.replace("        self.count\n", "        self.count + 100\n");
    let JoinOutcome::Joined { text, both_sides } = join_texts(
        "src/store.rs",
        base,
        &disjoint_cur,
        &disjoint_oth,
        merger,
        parser,
    ) else {
        panic!("expected disjoint impl-method join");
    };
    assert!(text.contains("self.count + 10") && text.contains("self.count + 100"));
    assert_eq!(
        both_sides,
        vec![MarkedSymbol {
            qualname: "Store".to_owned(),
            kind: SymbolKind::Impl,
        }]
    );

    // 2. Dual-edited method in one `impl` block: marks both `Store` and `Store::save`.
    let same_method_cur = base.replace("self.count + 1", "self.count.saturating_add(1)");
    let same_method_oth = base.replace("        step4\n", "        step4.max(1)\n");
    let JoinOutcome::Joined { text, both_sides } = join_texts(
        "src/store.rs",
        base,
        &same_method_cur,
        &same_method_oth,
        merger,
        parser,
    ) else {
        panic!("expected dual-edited impl-method join");
    };
    assert!(text.contains("saturating_add(1)") && text.contains("step4.max(1)"));
    assert_eq!(
        both_sides,
        vec![
            MarkedSymbol {
                qualname: "Store".to_owned(),
                kind: SymbolKind::Impl,
            },
            MarkedSymbol {
                qualname: "Store::save".to_owned(),
                kind: SymbolKind::Method,
            },
        ]
    );
}

fn assert_duplicate_impl_fixture(merger: &dyn LineMerger, parser: &dyn SymbolParser) {
    // Duplicate inherent `impl` blocks fail closed via `AmbiguousSymbol`.
    let dup_base = concat!(
        "pub struct Store;\n\n",
        "impl Store {\n",
        "    pub fn first() -> u32 { 1 }\n",
        "}\n\n",
        "impl Store {\n",
        "    pub fn second() -> u32 { 2 }\n",
        "}\n",
    );
    let dup_cur = dup_base.replace("-> u32 { 1 }", "-> u32 { 10 }");
    let dup_oth = dup_base.replace("-> u32 { 2 }", "-> u32 { 20 }");
    assert_eq!(
        join_texts(
            "src/dup_impl.rs",
            dup_base,
            &dup_cur,
            &dup_oth,
            merger,
            parser,
        ),
        JoinOutcome::Held(HoldReason::SymbolCheck(SymbolHoldReason::AmbiguousSymbol {
            side: JoinSide::Base,
            qualname: "Store".to_owned(),
            kind: SymbolKind::Impl,
        }))
    );
}

fn assert_comments_cfg_non_rust_and_pre_holds(merger: &dyn LineMerger, parser: &dyn SymbolParser) {
    // Comment-only edits in Rust follow Git alone (no false marking).
    let base = "pub fn greet(name: &str) -> String {\n    let prefix = \"hi\";\n    let sep = \", \";\n    let end = \"!\";\n    format!(\"{prefix}{sep}{name}{end}\")\n}\n";
    let cur = format!("/// Greets a caller.\n{base}");
    let oth = base.replace("    format!(", "    // Assemble greeting.\n    format!(");
    let JoinOutcome::Joined { text, both_sides } =
        join_texts("src/greet.rs", base, &cur, &oth, merger, parser)
    else {
        panic!("expected clean comment join");
    };
    assert_eq!(both_sides, Vec::new());
    assert!(text.contains("/// Greets a caller.") && text.contains("// Assemble greeting."));

    // Ambiguous cfg variants fail closed.
    let cfg_base = "#[cfg(unix)]\npub fn os_id() -> u8 { 1 }\n\n#[cfg(not(unix))]\npub fn os_id() -> u8 { 2 }\n\npub fn a() -> u8 { 1 }\n\npub fn b() -> u8 { 2 }\n";
    let cfg_cur = cfg_base.replace("pub fn a() -> u8 { 1 }", "pub fn a() -> u8 { 10 }");
    let cfg_oth = cfg_base.replace("pub fn b() -> u8 { 2 }", "pub fn b() -> u8 { 20 }");
    assert_eq!(
        join_texts(
            "src/platform.rs",
            cfg_base,
            &cfg_cur,
            &cfg_oth,
            merger,
            parser
        ),
        JoinOutcome::Held(HoldReason::SymbolCheck(SymbolHoldReason::AmbiguousSymbol {
            side: JoinSide::Base,
            qualname: "os_id".to_owned(),
            kind: SymbolKind::Fn,
        }))
    );

    // Non-Rust files (TOML) join cleanly without symbol check.
    let toml_base = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[features]\ndefault = []\n";
    let toml_cur = toml_base.replace("0.1.0", "0.2.0");
    let toml_oth = toml_base.replace("default = []", "default = [\"fast\"]");
    let JoinOutcome::Joined { text, both_sides } = join_texts(
        "Cargo.toml",
        toml_base,
        &toml_cur,
        &toml_oth,
        merger,
        parser,
    ) else {
        panic!("expected toml join");
    };
    assert_eq!(both_sides, Vec::new());
    assert!(text.contains("0.2.0") && text.contains("default = [\"fast\"]"));
}

fn assert_pre_merge_holds(merger: &dyn LineMerger, parser: &dyn SymbolParser) {
    let both_added = FileSides {
        path: "src/new.rs",
        base: None,
        current: Some(b"pub fn x() {}\n"),
        other: Some(b"pub fn y() {}\n"),
    };
    assert_eq!(
        join_file_default(both_added, merger, parser).unwrap(),
        JoinOutcome::Held(HoldReason::BothAdded)
    );
    let del_mod = FileSides {
        path: "src/old.rs",
        base: Some(b"pub fn old() {}\n"),
        current: None,
        other: Some(b"pub fn old() { let _ = 1; }\n"),
    };
    assert_eq!(
        join_file_default(del_mod, merger, parser).unwrap(),
        JoinOutcome::Held(HoldReason::DeleteModifyConflict)
    );
    let binary = FileSides {
        path: "asset.bin",
        base: Some(b"abc"),
        current: Some(b"ab\0c"),
        other: Some(b"abd"),
    };
    assert_eq!(
        join_file_default(binary, merger, parser).unwrap(),
        JoinOutcome::Held(HoldReason::Binary)
    );
    let too_large = FileSides {
        path: "src/big.rs",
        base: Some(b"123456"),
        current: Some(b"123456"),
        other: Some(b"123456"),
    };
    assert_eq!(
        join_file(too_large, merger, parser, 4).unwrap(),
        JoinOutcome::Held(HoldReason::TooLarge)
    );
}

pub fn run_fixture_suite(merger: &dyn LineMerger, parser: &dyn SymbolParser) {
    assert_disjoint_and_same_fn_fixtures(merger, parser);
    assert_conflict_and_mismerge_fixtures(merger, parser);
    assert_125_conflict_fixture(merger, parser);
    assert_impl_method_fixtures(merger, parser);
    assert_duplicate_impl_fixture(merger, parser);
    assert_comments_cfg_non_rust_and_pre_holds(merger, parser);
    assert_pre_merge_holds(merger, parser);
}
