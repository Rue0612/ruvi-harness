//! Rule (Rue, 2026-12-13): no giant source files.
//!
//! Every `.rs` file in the workspace stays at or under
//! [`MAX_FILE_LINES`] lines so it can be read and reviewed by hand. Tests kept
//! in their own file count on their own. Functions have their own 100-line
//! limit enforced by `clippy::too_many_lines` (see `clippy.toml`). See
//! `AGENTS.md` rule 9.

use std::fs;
use std::path::{Path, PathBuf};

/// Largest allowed size of a `.rs` file, in lines.
const MAX_FILE_LINES: usize = 500;

/// Workspace crates enforced by this rule.
const WORKSPACE_CRATES: &[&str] = &[
    "collective",
    "ruvi-harness-sandbox",
    "ruvi-harnessd",
    "ruvi-harness",
    "ruvi-harness-indexer",
];

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Path relative to `crates/`, with `/` separators on every platform.
fn relative_name(path: &Path, root: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let parts: Vec<_> = relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

fn line_count(text: &str) -> usize {
    text.lines().count()
}

#[test]
fn source_files_stay_under_the_line_limit() {
    let root = crates_dir();
    let mut files = Vec::new();
    for krate in WORKSPACE_CRATES {
        for sub in ["src", "tests", "benches", "examples"] {
            rust_sources(&root.join(krate).join(sub), &mut files);
        }
    }
    assert_ne!(files, [] as [PathBuf; 0]);

    let mut problems = Vec::new();
    for file in &files {
        let name = relative_name(file, &root);
        let lines = line_count(&fs::read_to_string(file).unwrap());
        if lines > MAX_FILE_LINES {
            problems.push(format!(
                "{name}: {lines} lines, over the {MAX_FILE_LINES}-line limit; split it into smaller modules"
            ));
        }
    }

    assert!(
        problems.is_empty(),
        "file size rule (AGENTS.md rule 9):\n{}",
        problems.join("\n")
    );
}
