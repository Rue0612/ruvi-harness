//! What the memory is told of an agent's work, from a real worktree.

use std::fs;
use std::sync::mpsc::{Sender, channel};

use collective::stats::log::replay;
use serde_json::json;

use super::*;
use crate::agent_memory_search::tests as search;
use crate::agent_test_note::tests::work;
use crate::backend::{
    AgentBackend, BackendCapabilities, BackendError, CancelHandle, PromptRequest, SessionHandle,
    SessionOpenRequest, TurnHooks, TurnReport,
};
use crate::cartography::TreeSymbols;
use crate::chats::ChatKey;
use crate::test_agent::{ID, fixture};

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

/// An agent that tells what it was sent.
struct Hears(Sender<String>);

impl AgentBackend for Hears {
    fn provider_id(&self) -> &'static str {
        "hears"
    }

    fn initialize(&mut self) -> Result<BackendCapabilities, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn open_session(&mut self, _: &SessionOpenRequest) -> Result<SessionHandle, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn cancel_handle(&mut self, _: &str) -> Result<CancelHandle, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        Ok(())
    }

    fn send_prompt_hooked(
        &mut self,
        prompt: &PromptRequest,
        _: &mut dyn TurnHooks,
    ) -> Result<TurnReport, BackendError> {
        self.0.send(prompt.prompt.clone()).unwrap();
        Ok(TurnReport::default())
    }
}

#[test]
fn only_the_first_message_of_a_conversation_comes_after_the_titles() {
    let kept = search::fixture(search::limits(), Ok(search::files(&["src/limits.rs"])));
    kept.notes.begin();
    let mut fx = fixture();
    fx.notes = Some(Arc::new(kept.notes));
    let (tell, sent) = channel();
    fx.attach_working_agent(Box::new(Hears(tell)));
    let message = "Look at src/limits.rs";
    let mut added = Vec::new();
    for has_titles in [true, false] {
        fx.call("agent/prompt", &json!({ "prompt": message }))
            .unwrap();
        let heard = sent.recv().unwrap();
        assert!(heard.ends_with(message), "{heard}");
        assert_eq!(heard.contains("The limit is odd"), has_titles, "{heard}");
        added.push(heard.len() - message.len());
    }
    // What came before the messages is counted.
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    let log = replay(&fx.sup.chats.stats_home(&key), ID).unwrap();
    assert!(added[0] > 0);
    assert_eq!(log.injected_bytes, added.iter().sum::<usize>() as u64);
    assert_eq!(log.stats.turns(), 2);
}
