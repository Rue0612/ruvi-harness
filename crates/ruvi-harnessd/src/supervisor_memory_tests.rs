//! What the memory is told of an agent's work, from a real worktree.

use std::fs;

use super::*;
use crate::agent_test_note::tests::work;
use crate::cartography::TreeSymbols;
use crate::test_agent::{ID, fixture};
use crate::worktrees::WorktreeStore;

#[test]
fn the_work_is_the_agents_change_against_the_accepted_code() {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();
    let agent = WorkOfAgent {
        supervisor: fx.sup.clone(),
        root: fx.repo.clone(),
        id: ID.to_owned(),
    };
    // The parser needs a sandbox, so its answer for that commit is given.
    let (commit, ..) = fx.sup.work_files(&fx.repo, ID).unwrap();
    let known = work(&[("src/spend.rs", &["add"])], &[]).accepted;
    let trees = fx.sup.cartography.trees.for_repo(&store.objects()[0]);
    let _ = trees.insert(Some(commit), TreeSymbols::clone(&known));

    fs::write(worktree.path.join("counter.rs"), "fn add() {}\n").unwrap();
    let now = agent.work().unwrap();
    assert_eq!(now.changed, ["counter.rs"]);
    assert!(now.accepted.files.keys().eq(known.files.keys()));
}
