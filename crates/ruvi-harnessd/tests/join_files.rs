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

mod join_files {
    pub mod fixtures;
}

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use collective::cartography::symbol::{FileSymbols, SymbolError};
use ruvi_harness_sandbox::{Bubblewrap, NO_GLOBAL_CONFIG};
use ruvi_harnessd::cartography::{
    BlobIndex, DEFAULT_BLOB_TIMEOUT, INDEXER_PROGRAM_NAME, find_indexer, index_blobs,
};
use ruvi_harnessd::git_reader::find_git;
use ruvi_harnessd::join::{
    JoinError, LineMergeOutcome, LineMerger, MERGE_CPU_SECS, MergeFileSandbox, SymbolParser,
};

fn in_ci() -> bool {
    std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some()
}

fn has_conflict_marker(stdout: &[u8]) -> bool {
    stdout
        .split(|&byte| byte == b'\n')
        .any(|line| line.strip_suffix(b"\r").unwrap_or(line) == b"<<<<<<< current")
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
        let mut command = Command::new(&self.git);
        command
            .current_dir(dir.path())
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG)
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C");
        if let Some(parent) = dir.path().parent() {
            command.env("GIT_CEILING_DIRECTORIES", parent);
        }
        let output = command
            .args([
                "--no-replace-objects",
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.attributesFile=/dev/null",
                "-c",
                "merge.conflictStyle=merge",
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
            Some(1..=127) if has_conflict_marker(&output.stdout) => Ok(LineMergeOutcome::Conflict),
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
    join_files::fixtures::run_fixture_suite(
        &TestGitMergeFile { git },
        &TestDirectIndexer { helper },
    );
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
    join_files::fixtures::run_fixture_suite(&merger, &parser);
}
