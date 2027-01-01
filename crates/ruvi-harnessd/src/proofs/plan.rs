//! Which tests of a turn get a proof, how to name them to `cargo test`, and
//! which files the red tree takes from the head (design §3–§4).

use std::collections::BTreeSet;

use collective::cartography::arch_diff::{SymbolDiff, SymbolKey};
use collective::cartography::symbol::{QUALNAME_SEPARATOR, SymbolKind};

/// Qualname segment of a test module.
const TEST_QUALNAME_SEGMENT: &str = "tests";
/// File name suffix of a sibling test module.
const TEST_FILE_SUFFIX: &str = "_tests.rs";
/// File name of a test module that lives in its parent's directory.
const TEST_FILE_NAME: &str = "tests.rs";
/// Directory of a crate's integration tests.
const INTEGRATION_DIR: &str = "tests";
/// Directory of a crate's sources.
const SOURCE_DIR: &str = "src";
/// Rust source extension.
const RUST_EXTENSION: &str = ".rs";
/// File names that hold a crate root or a directory module, not a module
/// of their own name.
const ROOT_FILES: &[&str] = &["lib", "main", "mod"];
/// File name of an integration test whose module has its own directory.
const INTEGRATION_MAIN: &str = "main";

/// Why a test cannot be proven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unprovable {
    /// The test lives in a file that also holds changed code, so the red tree
    /// cannot take the new test without the new code (2026-12-21).
    InSourceFile,
    /// No `Cargo.toml` above the file, or the file is not under its crate's
    /// `src/` or `tests/`.
    NoCrate,
    /// The test is not in the old code's build (its module is declared by
    /// a changed source file), so there is nothing to fail.
    NotInOldCode,
    /// Cargo built nothing, because a crate is not on this computer.
    MissingCrate,
}

/// The `cargo test` target a test is built in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TestTarget {
    /// A unit test in the crate's library or binaries.
    Unit,
    /// An integration test file, by its `--test` name.
    Integration(String),
}

/// One test to run on the red and head trees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedTest {
    /// The test's symbol.
    pub key: SymbolKey,
    /// Directory of the crate's `Cargo.toml`, from the repository root
    /// (empty for the root).
    pub crate_dir: String,
    /// Where the test is built.
    pub target: TestTarget,
    /// The path libtest prints and `--exact` matches.
    pub test_path: String,
}

/// What to run for a turn's proofs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProofPlan {
    /// Tests to run, in symbol order.
    pub tests: Vec<PlannedTest>,
    /// Tests that cannot be proven, and why.
    pub unprovable: Vec<(SymbolKey, Unprovable)>,
    /// Changed files the red tree takes from the head; every other path
    /// keeps its base version.
    pub red_files: BTreeSet<String>,
}

/// The proof plan of a turn: tests among the added and changed symbols of
/// `diff`, `crate_dirs` being the directories that hold a `Cargo.toml` in
/// the head tree and `changed_paths` every path the turn changed.
#[must_use]
pub fn plan_proofs(
    diff: &SymbolDiff,
    crate_dirs: &BTreeSet<String>,
    changed_paths: &BTreeSet<String>,
) -> ProofPlan {
    let mut plan = ProofPlan::default();
    for key in diff.added_symbols.iter().chain(&diff.changed_symbols) {
        // A test that only moved says nothing about this change.
        if !is_test(key) || diff.moved_symbols.contains_key(key) {
            continue;
        }
        if !is_test_file(&key.path) {
            plan.unprovable
                .push((key.clone(), Unprovable::InSourceFile));
            continue;
        }
        match locate(key, crate_dirs) {
            Some(test) => plan.tests.push(test),
            None => plan.unprovable.push((key.clone(), Unprovable::NoCrate)),
        }
    }
    plan.red_files = changed_paths
        .iter()
        .filter(|path| is_test_file(path))
        .cloned()
        .collect();
    plan
}

/// Whether `key` may be a test: a free `fn` in a test module or test file.
pub(crate) fn is_test(key: &SymbolKey) -> bool {
    key.kind == SymbolKind::Fn
        && (key
            .qualname
            .split(QUALNAME_SEPARATOR)
            .any(|segment| segment == TEST_QUALNAME_SEGMENT)
            || is_test_file(&key.path))
}

/// Whether every symbol in `path` is test code: a `tests.rs` or sibling
/// `_tests.rs` file, or a file under a `tests/` directory.
fn is_test_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name == TEST_FILE_NAME
        || name.ends_with(TEST_FILE_SUFFIX)
        || path.split('/').any(|s| s == INTEGRATION_DIR)
}

/// The crate, target and libtest path of a test, from the nearest crate
/// directory above its file. A module declared with `#[path]` is not seen;
/// its test is then not found in the head run and dropped.
pub(crate) fn locate(key: &SymbolKey, crate_dirs: &BTreeSet<String>) -> Option<PlannedTest> {
    let (crate_dir, rest) = crate_dirs
        .iter()
        .filter_map(|dir| relative(&key.path, dir).map(|rest| (dir, rest)))
        .max_by_key(|(dir, _)| dir.len())?;
    let rest = rest.strip_suffix(RUST_EXTENSION)?;
    let (top, inner) = rest.split_once('/')?;
    let mut modules: Vec<&str> = inner.split('/').collect();
    let target = match top {
        SOURCE_DIR => TestTarget::Unit,
        INTEGRATION_DIR => {
            let name = modules.remove(0);
            if modules.as_slice() == [INTEGRATION_MAIN] {
                modules.clear();
            } else if !modules.is_empty() {
                return None;
            }
            TestTarget::Integration(name.to_owned())
        }
        _ => return None,
    };
    if modules.last().is_some_and(|m| ROOT_FILES.contains(m)) {
        modules.pop();
    }
    modules.push(&key.qualname);
    Some(PlannedTest {
        key: key.clone(),
        crate_dir: crate_dir.clone(),
        target,
        test_path: modules.join(QUALNAME_SEPARATOR),
    })
}

/// `path` relative to directory `dir` (`""` is the repository root).
fn relative<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() {
        return Some(path);
    }
    path.strip_prefix(dir)?.strip_prefix('/')
}
