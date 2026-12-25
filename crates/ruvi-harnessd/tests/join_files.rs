//! Real conflict fixture suite for the daemon 3-way file joiner and Rust AST
//! symbol check (`docs/collective-design.md` §8, §10 PR 2).
//!
//! Runs the full suite of realistic conflict fixtures through:
//! 1. Real `git merge-file -p -q` + real `ruvi-harness-indexer` (locally and in
//!    CI), verifying real 3-way line merges and `sha256-ast1` hashes end to end.
//! 2. Full `bwrap --unshare-all` + `sandbox-exec` confinement
//!    (`ConfinedMergeFile` + `IndexerSymbolParser`) whenever `bwrap` is
//!    available, and unconditionally required when `CI` or `GITHUB_ACTIONS` is
//!    set.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use collective::cartography::symbol::{FileSymbols, SymbolError, SymbolKind};
use ruvi_harness_sandbox::{Bubblewrap, NO_GLOBAL_CONFIG};
use ruvi_harnessd::cartography::{
    BlobIndex, DEFAULT_BLOB_TIMEOUT, INDEXER_PROGRAM_NAME, find_indexer, index_blobs,
};
use ruvi_harnessd::git_reader::find_git;
use ruvi_harnessd::join::{
    FileSides, HoldReason, JoinError, JoinOutcome, JoinSide, LineMergeOutcome, LineMerger,
    MERGE_CPU_SECS, MarkedSymbol, MergeFileSandbox, SymbolHoldReason, SymbolParser, join_file,
    join_file_default,
};

fn in_ci() -> bool {
    std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some()
}

/// Test-only `LineMerger` backed by real `git merge-file -p -q` in a fresh
/// temporary directory, used locally when `bwrap` is absent. Production code
/// always uses `ConfinedMergeFile`.
struct TestGitMergeFile {
    git: PathBuf,
}

impl LineMerger for TestGitMergeFile {
    fn merge_3way(
        &self,
        base: &[u8],
        current: &[u8],
        other: &[u8],
    ) -> Result<LineMergeOutcome, JoinError> {
        let dir = tempfile::tempdir().map_err(JoinError::Staging)?;
        fs::write(dir.path().join("current"), current).map_err(JoinError::Staging)?;
        fs::write(dir.path().join("base"), base).map_err(JoinError::Staging)?;
        fs::write(dir.path().join("other"), other).map_err(JoinError::Staging)?;
        let output = Command::new(&self.git)
            .current_dir(dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG)
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("LC_ALL", "C")
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.attributesFile=/dev/null",
                "merge-file",
                "-p",
                "-q",
                "--",
                "current",
                "base",
                "other",
            ])
            .output()
            .map_err(JoinError::MergeSpawn)?;
        match output.status.code() {
            Some(0) => Ok(LineMergeOutcome::Clean(output.stdout)),
            Some(1..=127) if !output.stdout.is_empty() => Ok(LineMergeOutcome::Conflict),
            other => Err(JoinError::MergeFailed {
                detail: format!(
                    "exit {other:?}: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            }),
        }
    }
}

/// Test-only `SymbolParser` backed by the real built `ruvi-harness-indexer`
/// binary, used locally when `bwrap` is absent. Production code always uses
/// `IndexerSymbolParser`.
struct TestDirectIndexer {
    helper: PathBuf,
}

impl SymbolParser for TestDirectIndexer {
    fn parse_rust_file(&self, path: &str, bytes: &[u8]) -> Result<Option<FileSymbols>, JoinError> {
        Ok(self.parse_batch(path, &[bytes])?.pop().flatten())
    }

    fn parse_four_sides(
        &self,
        path: &str,
        sides: [&[u8]; 4],
    ) -> Result<[Option<FileSymbols>; 4], JoinError> {
        self.parse_batch(path, &sides)?
            .try_into()
            .map_err(|_| JoinError::MergeFailed {
                detail: "unexpected indexer batch length".to_owned(),
            })
    }
}

impl TestDirectIndexer {
    fn parse_batch(
        &self,
        path: &str,
        blobs: &[&[u8]],
    ) -> Result<Vec<Option<FileSymbols>>, JoinError> {
        let answers = index_blobs(&|| Command::new(&self.helper), blobs, DEFAULT_BLOB_TIMEOUT)?;
        let mut parsed = Vec::with_capacity(answers.len());
        for answer in answers {
            match answer {
                BlobIndex::Symbols { symbols, .. } => {
                    match FileSymbols::new(path.to_owned(), symbols) {
                        Ok(fs) => parsed.push(Some(fs)),
                        Err(SymbolError::Path(err)) => {
                            return Err(JoinError::InvalidPath(err.to_string()));
                        }
                        Err(_) => parsed.push(None),
                    }
                }
                BlobIndex::Skipped(_) => parsed.push(None),
            }
        }
        Ok(parsed)
    }
}

fn find_built_indexer() -> Option<PathBuf> {
    let trampoline = PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd"));
    if let Some(helper) = find_indexer(&trampoline) {
        return Some(helper);
    }
    let fallback = std::env::current_exe()
        .ok()?
        .parent()?
        .parent()?
        .join(INDEXER_PROGRAM_NAME);
    fallback.is_file().then_some(fallback)
}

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

fn run_fixture_suite(merger: &dyn LineMerger, parser: &dyn SymbolParser) {
    assert_disjoint_and_same_fn_fixtures(merger, parser);
    assert_conflict_and_mismerge_fixtures(merger, parser);
    assert_comments_cfg_non_rust_and_pre_holds(merger, parser);
    assert_pre_merge_holds(merger, parser);
}

#[test]
fn confined_merge_file_policy_and_args_always_confine() {
    let staging = PathBuf::from("/tmp/ruvi-join-policy-check");
    let sandbox = MergeFileSandbox {
        bubblewrap: Bubblewrap::at(PathBuf::from("/usr/bin/bwrap")),
        trampoline: PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")),
        git: PathBuf::from("/usr/bin/git"),
    };
    let policy = sandbox.policy(&staging);
    assert!(!policy.network);
    assert!(policy.read.contains(&staging));
    assert!(!policy.write.contains(&staging));
    assert_eq!(policy.limits.cpu_secs, Some(MERGE_CPU_SECS));

    let cmd = sandbox.command(&staging);
    assert_eq!(cmd.get_program(), "/usr/bin/bwrap");
    assert_eq!(cmd.get_envs().len(), 0);
}

#[test]
fn local_real_git_and_indexer_fixtures() {
    let Some(helper) = find_built_indexer() else {
        assert!(
            !in_ci(),
            "ruvi-harness-indexer missing next to ruvi-harnessd"
        );
        eprintln!("skipping local_real_git_and_indexer_fixtures: run `cargo test --workspace`");
        return;
    };
    let git = find_git(std::env::var_os("PATH").as_deref()).expect("git in PATH");
    run_fixture_suite(&TestGitMergeFile { git }, &TestDirectIndexer { helper });
}

#[cfg(target_os = "linux")]
#[test]
fn confined_join_real_fixtures() {
    let bwrap_works = Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|s| s.success());
    if !bwrap_works {
        assert!(!in_ci(), "bwrap must work in CI");
        eprintln!("skipping confined_join_real_fixtures: bwrap is missing or not permitted");
        return;
    }
    let trampoline = PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd"));
    let Some(_helper) = find_indexer(&trampoline) else {
        assert!(
            !in_ci(),
            "ruvi-harness-indexer missing next to ruvi-harnessd"
        );
        eprintln!("skipping confined_join_real_fixtures: run `cargo test --workspace`");
        return;
    };
    let staging = tempfile::tempdir().expect("staging dir");
    let merger = ruvi_harnessd::join::ConfinedMergeFile::new(
        trampoline.clone(),
        staging.path().to_path_buf(),
    )
    .expect("ConfinedMergeFile::new");
    let parser = ruvi_harnessd::join::IndexerSymbolParser::new(trampoline)
        .expect("IndexerSymbolParser::new");
    run_fixture_suite(&merger, &parser);
}
