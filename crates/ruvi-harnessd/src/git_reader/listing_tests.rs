//! Tree listings and raw diffs come from commits anyone can write, so the
//! parsers keep only regular files at ordinary paths and reject malformed
//! output instead of guessing.

use super::{
    MAX_PATH_BYTES, Skipped, TreeChange, TreeListing, parse_diff_tree, parse_history,
    parse_ls_tree, parse_titles,
};
use crate::git_reader::object_id::ObjectId;

const ID_A: &str = "1111111111111111111111111111111111111111";
const ID_B: &str = "2222222222222222222222222222222222222222";
const ZERO: &str = "0000000000000000000000000000000000000000";

fn id(text: &str) -> ObjectId {
    ObjectId::parse(text).expect("test id")
}

fn ls_record(mode: &str, kind: &str, object: &str, path: &[u8]) -> Vec<u8> {
    let mut record = format!("{mode} {kind} {object}\t").into_bytes();
    record.extend_from_slice(path);
    record.push(0);
    record
}

/// Regular and executable files are kept with their blob; symlinks and
/// submodules are counted, not listed.
#[test]
fn ls_tree_keeps_regular_files() {
    let mut output = ls_record("100644", "blob", ID_A, b"src/lib.rs");
    output.extend(ls_record("100755", "blob", ID_B, b"run.sh"));
    output.extend(ls_record("120000", "blob", ID_A, b"link"));
    output.extend(ls_record("160000", "commit", ID_B, b"vendor/sub"));
    let listing = parse_ls_tree(&output).expect("listing");
    let paths: Vec<(&str, bool)> = listing
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.executable))
        .collect();
    assert_eq!(paths, [("src/lib.rs", false), ("run.sh", true)]);
    assert_eq!(listing.files[0].blob, id(ID_A));
    let expected = Skipped {
        symlinks: 1,
        submodules: 1,
        ..Skipped::default()
    };
    assert_eq!(listing.skipped, expected);
}

/// Paths that could walk out of a checkout or into a git directory, non-UTF-8
/// paths and over-long paths are skipped, not returned. A tab inside a name is
/// ordinary (only the first tab separates the header).
#[test]
fn ls_tree_skips_unsafe_paths() {
    let long = vec![b'a'; MAX_PATH_BYTES + 1];
    let unsafe_paths: [&[u8]; 7] = [
        b"../etc/passwd",
        b"a/./b",
        b".git/config",
        b"x/.GIT/hooks",
        b"a//b",
        b"\xff.rs",
        &long,
    ];
    let mut output = Vec::new();
    for path in unsafe_paths {
        output.extend(ls_record("100644", "blob", ID_A, path));
    }
    output.extend(ls_record("100644", "blob", ID_A, b"tab\tname.rs"));
    let listing = parse_ls_tree(&output).expect("listing");
    assert_eq!(listing.skipped.unsafe_paths, unsafe_paths.len());
    assert_eq!(listing.files.len(), 1);
    assert_eq!(listing.files[0].path, "tab\tname.rs");
}

/// An empty tree lists nothing; malformed records and short ids are errors.
#[test]
fn ls_tree_rejects_malformed_output() {
    assert_eq!(parse_ls_tree(b"").expect("empty"), TreeListing::default());
    let bad: [&[u8]; 4] = [
        b"100644 blob abc\tpath\0",
        b"100644 blob\0",
        b"no-tab-here\0",
        b"100644 blob 1111111111111111111111111111111111111111 extra\tp\0",
    ];
    for output in bad {
        assert!(parse_ls_tree(output).is_err(), "{output:?}");
    }
}

fn diff_record(
    old_mode: &str,
    new_mode: &str,
    old: &str,
    new: &str,
    status: char,
    path: &str,
) -> Vec<u8> {
    format!(":{old_mode} {new_mode} {old} {new} {status}\0{path}\0").into_bytes()
}

/// Added, deleted and modified files map to the blob on each side; a file
/// turned into a symlink keeps only its old side; symlink-only changes are
/// skipped.
#[test]
fn diff_tree_maps_sides() {
    let mut output = diff_record("000000", "100644", ZERO, ID_A, 'A', "new.rs");
    output.extend(diff_record("100644", "000000", ID_A, ZERO, 'D', "gone.rs"));
    output.extend(diff_record("100644", "100755", ID_A, ID_B, 'M', "mod.rs"));
    output.extend(diff_record("100644", "120000", ID_A, ID_B, 'T', "was_file"));
    output.extend(diff_record("120000", "120000", ID_A, ID_B, 'M', "link"));
    let diff = parse_diff_tree(&output).expect("diff");
    let expected = [
        TreeChange {
            path: "new.rs".into(),
            old: None,
            new: Some(id(ID_A)),
            replaced: false,
        },
        TreeChange {
            path: "gone.rs".into(),
            old: Some(id(ID_A)),
            new: None,
            replaced: false,
        },
        TreeChange {
            path: "mod.rs".into(),
            old: Some(id(ID_A)),
            new: Some(id(ID_B)),
            replaced: false,
        },
        TreeChange {
            path: "was_file".into(),
            old: Some(id(ID_A)),
            new: None,
            replaced: true,
        },
    ];
    assert_eq!(diff.changes, expected);
    assert_eq!(diff.skipped.symlinks, 3);
}

/// Missing paths, missing markers and abbreviated ids are errors; unsafe
/// paths are skipped.
#[test]
fn diff_tree_rejects_malformed_output() {
    assert!(parse_diff_tree(b":100644 100644 1111 2222 M\0p\0").is_err());
    assert!(parse_diff_tree(&diff_record("100644", "100644", ID_A, ID_B, 'M', "p")[..90]).is_err());
    let no_marker = format!("100644 100644 {ID_A} {ID_B} M\0p\0");
    assert!(parse_diff_tree(no_marker.as_bytes()).is_err());
    let diff =
        parse_diff_tree(&diff_record("100644", "100644", ID_A, ID_B, 'M', "../x")).expect("diff");
    assert_eq!(diff.changes, []);
    assert_eq!(diff.skipped.unsafe_paths, 1);
}

#[test]
fn history_keeps_the_changes_of_each_commit_apart() {
    let mut output = format!("{ID_A}\0").into_bytes();
    output.extend(diff_record("100644", "100644", ID_A, ID_B, 'M', "a.rs"));
    output.extend(diff_record("000000", "100644", ZERO, ID_B, 'A', "b.rs"));
    output.extend(format!("{ID_B}\0").into_bytes());
    output.extend(diff_record("100644", "000000", ID_A, ZERO, 'D', "a.rs"));
    let history = parse_history(&output).expect("history");
    let paths = |at: usize| -> Vec<&str> {
        let changes = history[at].changes.iter();
        changes.map(|change| change.path.as_str()).collect()
    };
    assert_eq!(history.len(), 2);
    assert_eq!((paths(0), paths(1)), (vec!["a.rs", "b.rs"], vec!["a.rs"]));
    assert_eq!(parse_history(b"").expect("no commits"), []);
}

#[test]
fn history_rejects_malformed_output() {
    let change = diff_record("100644", "100644", ID_A, ID_B, 'M', "a.rs");
    assert!(parse_history(&change).is_err(), "a change of no commit");
    assert!(parse_history(b"HEAD\0").is_err());
    assert!(parse_history(format!("{ID_A}\0:100644\0").as_bytes()).is_err());
}

/// Anyone can write a title and the names of files.
#[test]
fn titles_come_with_their_files_and_no_unsafe_path() {
    let output =
        b"\x01Add a::b\0\nsrc/a.rs\0src/b.rs\0\x01Nothing here\0\x01Leave\0\n../out.rs\0c.rs\0";
    let commits = parse_titles(output).unwrap();
    let said: Vec<_> = commits
        .iter()
        .map(|commit| (commit.title.as_str(), commit.paths.join(" ")))
        .collect();
    let said: Vec<_> = said.iter().map(|(t, p)| (*t, p.as_str())).collect();
    assert_eq!(
        said,
        [
            ("Add a::b", "src/a.rs src/b.rs"),
            ("Nothing here", ""),
            ("Leave", "c.rs")
        ]
    );
    assert!(parse_titles(b"src/a.rs\0").is_err(), "a file of no commit");
}
