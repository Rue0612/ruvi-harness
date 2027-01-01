//! Which files of a pull request get the user's newest code, without the
//! sandboxes that join texts.

use std::collections::BTreeMap;

use super::*;
use crate::test_agent::{fixture, git as run_git};
use crate::worktrees::WorktreeStore;

const OLD: &str = "one\n";
const OURS: &str = "one!\n";
const THEIRS: &str = "uno\n";

/// What the user has, and what their last commit has.
#[derive(Default)]
struct Fake {
    here: BTreeMap<&'static str, &'static str>,
    committed: BTreeMap<&'static str, &'static str>,
    fits: bool,
}

impl Texts for Fake {
    fn here(&self, path: &str) -> Result<Text, String> {
        Ok(self.here.get(path).map(|&text| text.to_owned()))
    }

    fn committed(&mut self, path: &str) -> Result<Text, String> {
        Ok(self.committed.get(path).map(|&text| text.to_owned()))
    }

    fn clash(&mut self, _path: &str, _sides: [Option<&str>; 3]) -> Result<bool, String> {
        Ok(!self.fits)
    }
}

fn file(before: Option<&str>, after: Option<&str>) -> AcceptedFile {
    AcceptedFile {
        path: "a.rs".to_owned(),
        before: before.map(str::to_owned),
        after: after.map(str::to_owned),
    }
}

/// What the agent's file becomes, when the user has `here` and committed
/// `committed`.
fn newest(here: Option<&'static str>, committed: Option<&'static str>, fits: bool) -> Vec<Text> {
    let of = |text: Option<&'static str>| text.map(|text| ("a.rs", text)).into_iter().collect();
    let mut texts = Fake {
        here: of(here),
        committed: of(committed),
        fits,
    };
    let sent = [file(Some(OLD), Some(OURS))];
    let found = outdated(&sent, &mut texts).unwrap();
    found.into_iter().map(|file| file.after).collect()
}

#[test]
fn only_committed_code_that_clashes_reaches_the_agent() {
    let theirs = Some(THEIRS.to_owned());
    assert_eq!(newest(Some(THEIRS), Some(THEIRS), false), [theirs]);
    // Deleted there, and changed by the pull request.
    assert_eq!(newest(None, None, false), [None]);
    for (here, committed, fits) in [
        // Not pulled yet, and merged as it was.
        (Some(OLD), Some(OLD), false),
        (Some(OURS), Some(OURS), false),
        // GitHub joins the two by itself.
        (Some(THEIRS), Some(THEIRS), true),
        // The user is in the middle of an edit of their own.
        (Some(THEIRS), Some(OLD), false),
    ] {
        assert_eq!(newest(here, committed, fits), [], "{here:?} {committed:?}");
    }
}

#[test]
fn the_agent_is_told_what_it_had_changed() {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    let draft = TreeDraft::new(&store, fx.sup.free_index(&store)).unwrap();
    let files = [file(Some(OLD), Some(OURS))];
    let before = run_git(&fx.repo, &["status", "--porcelain"]);
    let change = fx.sup.change_of(&store, &draft, &files).unwrap();
    assert!(change.contains("\n-one\n+one!"), "{change}");
    assert_eq!(run_git(&fx.repo, &["status", "--porcelain"]), before);

    let gone = [file(Some(OURS), None)];
    let text = told(&gone, &change);
    assert!(text.contains("- a.rs (deleted)\n"), "{text}");
    assert!(text.contains("+one!") && text.contains("same pull request"));
    let long = told(&gone, &"x".repeat(MAX_CHANGE_CHARS * 2));
    assert!(long.chars().count() < MAX_CHANGE_CHARS + HEADER.len() + TASK.len() + 100);
}
