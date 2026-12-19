use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;

const WORKTREE: &str = "/data/agents/claude-1";

fn entry(path: &str, line: usize, severity: &str, message: &str) -> Value {
    json!({
        "buffer": 1,
        "path": path,
        "line": line,
        "col": 4,
        "endLine": line,
        "endCol": 9,
        "severity": severity,
        "source": "rustc",
        "code": "E0308",
        "message": message,
    })
}

fn snapshot(entries: &[Value]) -> Snapshot {
    Snapshot::from_editor(&Value::Array(entries.to_vec()), Path::new(WORKTREE), &[])
}

/// Verifies that only files inside the agent's worktree are kept, relative to
/// it, and that the editor's other buffers (the user's checkout) are neither
/// kept nor counted: the agent's sandbox sees only its worktree, so nothing
/// else may reach it, not even as a count.
#[test]
fn keeps_only_worktree_files_relative_to_it() {
    let snap = snapshot(&[
        entry(
            "/data/agents/claude-1/src/lib.rs",
            2,
            "error",
            "mismatched types",
        ),
        entry(
            "/home/rue/project/src/lib.rs",
            2,
            "error",
            "secret elsewhere",
        ),
        entry(
            "/data/agents/claude-10/src/lib.rs",
            2,
            "error",
            "sibling worktree",
        ),
    ]);
    assert_eq!(snap.dropped, 0);
    assert_eq!(snap.diagnostics.len(), 1);
    assert_eq!(snap.diagnostics[0].path, PathBuf::from("src/lib.rs"));
    assert!(!snap.render(None, MAX_SHOWN_DIAGNOSTICS).contains("secret"));
}

/// Verifies that paths able to escape the worktree lexically (`..`), relative
/// paths and the worktree itself are refused, since the check is a prefix
/// test on components and must not be fooled by unnormalized paths. A `.` in
/// the middle names the same file (`Path::components` drops it), so it stays.
#[test]
fn refuses_paths_that_could_escape() {
    let snap = snapshot(&[
        entry("/data/agents/claude-1/../other/src/lib.rs", 0, "error", "a"),
        entry("src/lib.rs", 0, "error", "c"),
        entry(WORKTREE, 0, "error", "d"),
        entry("/data/agents/claude-1/./src/lib.rs", 0, "error", "b"),
    ]);
    assert_eq!(snap.diagnostics.len(), 1);
    assert_eq!(snap.diagnostics[0].path, PathBuf::from("src/lib.rs"));
}

/// Verifies that an alias of the worktree (its canonical path when the
/// editor resolved a symlink) is accepted like the worktree itself.
#[test]
fn accepts_an_alias_of_the_worktree() {
    let raw = Value::Array(vec![entry(
        "/real/claude-1/src/main.rs",
        0,
        "warning",
        "unused",
    )]);
    let snap = Snapshot::from_editor(
        &raw,
        Path::new(WORKTREE),
        &[PathBuf::from("/real/claude-1")],
    );
    assert_eq!(snap.diagnostics[0].path, PathBuf::from("src/main.rs"));
}

/// Verifies that malformed entries and buffers without a file are counted as
/// dropped instead of failing the whole snapshot, and that a non-array answer
/// gives an empty snapshot: one bad entry must not hide the others.
#[test]
fn counts_unreadable_entries() {
    let no_path = json!({ "buffer": 3, "line": 0, "col": 0, "endLine": 0, "endCol": 1,
        "severity": "hint", "message": "scratch buffer" });
    let snap = snapshot(&[
        json!({ "path": "/data/agents/claude-1/a.rs", "severity": "fatal" }),
        no_path,
        entry("/data/agents/claude-1/a.rs", 0, "info", "ok"),
    ]);
    assert_eq!((snap.diagnostics.len(), snap.dropped), (1, 2));
    assert_eq!(
        Snapshot::from_editor(&json!({}), Path::new(WORKTREE), &[]),
        Snapshot::default()
    );
}

/// Verifies the cap on kept diagnostics and on message length, which bound
/// the memory a hostile language server can make the daemon hold.
#[test]
fn caps_count_and_text() {
    let long = "x".repeat(MAX_TEXT_CHARS * 2);
    let mut entries: Vec<Value> = (0..MAX_DIAGNOSTICS + 3)
        .map(|n| entry("/data/agents/claude-1/a.rs", n, "warning", "w"))
        .collect();
    entries.push(entry("/data/agents/claude-1/b.rs", 0, "error", &long));
    let snap = snapshot(&entries);
    assert_eq!(snap.diagnostics.len(), MAX_DIAGNOSTICS);
    assert_eq!(snap.dropped, 4);
    let snap = snapshot(&[entry("/data/agents/claude-1/b.rs", 0, "error", &long)]);
    assert_eq!(snap.diagnostics[0].message.chars().count(), MAX_TEXT_CHARS);
}

/// Verifies the rendering: a status line with counts, errors before
/// warnings, 1-based `path:line:col`, code and source, and the same entry
/// reported twice shown once.
#[test]
fn renders_errors_first_with_positions() {
    let warning = entry(
        "/data/agents/claude-1/a.rs",
        0,
        "warning",
        "unused variable",
    );
    let error = entry("/data/agents/claude-1/b.rs", 9, "error", "mismatched types");
    let snap = snapshot(&[warning.clone(), error, warning]);
    assert_eq!(
        snap.render(None, MAX_SHOWN_DIAGNOSTICS),
        "editor diagnostics: 1 error, 1 warning, 0 other\n\
         b.rs:10:5: error[E0308] (rustc): mismatched types\n\
         a.rs:1:5: warning[E0308] (rustc): unused variable"
    );
}

/// Verifies the `path` filter (a directory or a file prefix) and the line
/// that counts what the cap hides, so the agent knows it saw only part.
#[test]
fn filters_by_prefix_and_counts_hidden() {
    let entries: Vec<Value> = (0..MAX_SHOWN_DIAGNOSTICS + 2)
        .map(|n| entry("/data/agents/claude-1/src/a.rs", n, "error", "e"))
        .chain([entry("/data/agents/claude-1/tests/t.rs", 0, "error", "t")])
        .collect();
    let snap = snapshot(&entries);
    let all = snap.render(Some(Path::new("src")), MAX_SHOWN_DIAGNOSTICS);
    assert!(all.ends_with("2 more diagnostics not shown"));
    assert!(!all.contains("tests/t.rs"));
    let one = snap.render(Some(Path::new("tests/t.rs")), MAX_SHOWN_DIAGNOSTICS);
    assert_eq!(one.lines().count(), 2);
    assert_eq!(
        snap.count(Some(Path::new("src"))),
        MAX_SHOWN_DIAGNOSTICS + 2
    );
    let full = snap.render(Some(Path::new("src")), usize::MAX);
    assert_eq!(full.lines().count(), 1 + MAX_SHOWN_DIAGNOSTICS + 2);
}

/// Verifies that control characters in a message cannot break the one-line
/// layout the agent reads.
#[test]
fn cleans_hostile_messages() {
    let snap = snapshot(&[entry(
        "/data/agents/claude-1/a.rs",
        0,
        "error",
        "a\nb\u{1b}[31m",
    )]);
    let rendered = snap.render(None, MAX_SHOWN_DIAGNOSTICS);
    assert_eq!(rendered.lines().count(), 2);
    assert!(!rendered.contains('\u{1b}'));
}
