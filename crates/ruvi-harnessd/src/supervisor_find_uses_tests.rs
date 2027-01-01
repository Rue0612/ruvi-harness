//! Tests for the links of a worktree as it is now.

use std::collections::BTreeMap;
use std::sync::Arc;

use collective::cartography::refs::{FileRefs, RefKind, SymbolRef};
use collective::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
use collective::memory::anchor::TaggedHash;
use collective::verify::status::{Change, WorktreeStatus};
use serde_json::json;

use super::*;
use crate::agent_find_uses::FindUses;
use crate::cartography::{BlobIndex, BuildCode, TreeSymbols};
use crate::git_reader::Skipped;

const HASH: &str = "sha256-ast1:4444444444444444444444444444444444444444444444444444444444444444";
const HEAD: &str = "0101010101010101010101010101010101010101";

/// A worktree whose files are written as `function` or `function calls
/// other`; any other text can't be indexed.
#[derive(Clone, Debug, Default)]
struct Fake {
    committed: Vec<(&'static str, &'static str)>,
    changed: Vec<(&'static str, Option<&'static str>)>,
    no_commit: bool,
    truncated: bool,
}

fn indexed(text: &str) -> BlobIndex {
    let words: Vec<&str> = text.split_whitespace().collect();
    let (name, refs) = match words.as_slice() {
        [name] => (*name, Vec::new()),
        [name, "calls", other] => {
            let call = SymbolRef {
                from: 0,
                kind: RefKind::Calls,
                path: vec![(*other).to_owned()],
                on: None,
            };
            (*name, vec![call])
        }
        _ => return BlobIndex::Skipped(SkipCause::Crashed),
    };
    BlobIndex::Symbols {
        symbols: vec![SymbolRecord {
            qualname: name.to_owned(),
            kind: SymbolKind::Fn,
            hash: TaggedHash::parse(HASH).unwrap(),
            lines: LineSpan { start: 1, end: 3 },
        }],
        refs: FileRefs {
            refs,
            imports: Vec::new(),
            written: Vec::new(),
        },
    }
}

impl MapBackend for Fake {
    fn status(&self) -> Result<WorktreeStatus, String> {
        let change = |(path, text): &(&str, Option<&str>)| Change {
            path: (*path).to_owned(),
            deleted: text.is_none(),
        };
        Ok(WorktreeStatus {
            head: (!self.no_commit).then(|| HEAD.to_owned()),
            changes: self.changed.iter().map(change).collect(),
            truncated: self.truncated,
            ..WorktreeStatus::default()
        })
    }

    fn committed(&self, _head: &str) -> Result<Arc<TreeSymbols>, String> {
        unreachable!("find_uses needs the links too")
    }

    fn committed_links(&self, head: &str) -> Result<Arc<CommittedLinks>, String> {
        let file = |(path, text): &(&str, &str)| {
            let path = (*path).to_owned();
            (path.clone(), file_index(path, &indexed(text)))
        };
        Ok(Arc::new(CommittedLinks::from_tree(TreeIndex {
            tree: ObjectId::parse(head).unwrap(),
            files: self.committed.iter().map(file).collect::<BTreeMap<_, _>>(),
            crates: CrateNames::new(),
            build_code: BuildCode::default(),
            other_files: 0,
            skipped: Skipped::default(),
        })))
    }

    fn read_dirty(&self, paths: &[&str]) -> Vec<Result<(String, String), String>> {
        let read = |path: &&str| {
            let found = self.changed.iter().find(|(changed, _)| changed == path);
            let (_, text) = found.ok_or("no such file")?;
            Ok(((*path).to_owned(), text.unwrap_or_default().to_owned()))
        };
        paths.iter().map(read).collect()
    }

    fn index_dirty(&self, blobs: &[&[u8]]) -> Result<Vec<BlobIndex>, String> {
        let text = |blob: &&[u8]| indexed(std::str::from_utf8(blob).unwrap());
        Ok(blobs.iter().map(text).collect())
    }
}

impl UsesSource for Fake {
    fn uses(&self) -> Result<ProjectUses, String> {
        worktree_uses(self)
    }
}

/// Who uses `save` of `src/store.rs`.
fn users(fake: &Fake) -> Result<String, String> {
    let tool = FindUses::new(Box::new(fake.clone()));
    tool.answer(&json!({ "path": "src/store.rs", "qualname": "save" }))
}

fn project() -> Fake {
    Fake {
        committed: vec![
            ("src/a.rs", "run calls save"),
            ("src/b.rs", "stop calls save"),
            ("src/store.rs", "save"),
        ],
        ..Fake::default()
    }
}

/// The agent's own edits count before any commit: a new call shows, and one
/// it removed or whose file it deleted is gone.
#[test]
fn uses_are_the_ones_of_the_worktree_now() {
    let text = users(&project()).unwrap();
    assert!(text.contains(": 2 found, 0 not sure\n"), "{text}");
    let edited = Fake {
        changed: vec![
            ("src/a.rs", Some("run calls stop")),
            ("src/b.rs", None),
            ("src/new.rs", Some("fresh calls save")),
        ],
        ..project()
    };
    let text = users(&edited).unwrap();
    assert_eq!(
        text,
        "USES save in src/store.rs: 1 found, 0 not sure\nsrc/new.rs\n  fn fresh L1-3\n"
    );
}

/// A file that no longer parses may hide a use, so the answer says so.
#[test]
fn a_file_that_can_not_be_indexed_is_said() {
    let broken = Fake {
        changed: vec![("src/a.rs", Some("does not parse at all"))],
        ..project()
    };
    let text = users(&broken).unwrap();
    assert!(text.contains(": 1 found, 0 not sure\n"), "{text}");
    assert!(text.contains("1 Rust files could not be indexed"), "{text}");
}

/// Without every change, an old use could be shown as current.
#[test]
fn a_cut_list_of_changes_is_refused() {
    let cut = Fake {
        truncated: true,
        ..project()
    };
    assert!(users(&cut).unwrap_err().contains("files changed"));
}

#[test]
fn a_repository_without_a_commit_has_its_new_files() {
    let first = Fake {
        changed: vec![
            ("src/a.rs", Some("run calls save")),
            ("src/store.rs", Some("save")),
        ],
        no_commit: true,
        ..Fake::default()
    };
    assert!(users(&first).unwrap().contains("fn run L1-3"));
}
