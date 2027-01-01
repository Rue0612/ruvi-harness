//! What the memory is told of an agent's work, from a real worktree.

use std::fs;
use std::sync::mpsc::{Sender, channel};

use collective::memory::proposals::file_anchor;
use collective::memory::provenance::Provenance;
use collective::memory::store::NewNote;
use collective::stats::log::replay;
use serde_json::{Value, json};

use super::*;
use crate::agent_memory_search::tests as search;
use crate::agent_test_note::tests::work;
use crate::backend::{
    AgentBackend, BackendCapabilities, BackendError, CancelHandle, PromptRequest, SessionHandle,
    SessionOpenRequest, TurnHooks, TurnReport,
};
use crate::cartography::TreeSymbols;
use crate::chats::ChatKey;
use crate::models::ModelChoice;
use crate::project_chat::PROJECT_CHAT;
use crate::supervisor_project_chat::empty_chat;
use crate::test_agent::{Fixture, ID, fixture};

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

/// A daemon whose project's chat has two notes that wait.
fn with_waiting_notes() -> (Fixture, ChatKey, Vec<Value>) {
    let fx = fixture();
    let key = ChatKey::new(&fx.repo, PROJECT_CHAT).unwrap();
    let choice = ModelChoice {
        agent: "claude".to_owned(),
        model: None,
    };
    let hold = fx.sup.chats.hold(&key).unwrap();
    let chat = empty_chat(PROJECT_CHAT, choice);
    fx.sup.chats.store(&hold, &chat).unwrap();
    let started = fx.sup.chats.change_capsule(&key, "Ask", true, |_| {});
    started.unwrap();
    let task = fx.sup.chats.capsule(&key).unwrap().task_id;
    let memory = fx.sup.memories.of(&fx.repo, &fx.sup.config.memory);
    for title in ["How a version goes out", "Search is called `picker` here"] {
        let note = NewNote {
            title: title.to_owned(),
            body: "Look there.".to_owned(),
            task: Some(task.clone()),
            provenance: Provenance::Agent {
                agent_id: PROJECT_CHAT.to_owned(),
                session_id: task.clone(),
            },
            anchors: vec![file_anchor("docs/steps.md", "text")],
            evidence: None,
        };
        memory.as_ref().unwrap().with(|memory| memory.add(1, note));
    }
    let of = json!({ "id": PROJECT_CHAT });
    let waiting = fx.call("memory/waiting", &of).unwrap();
    let notes = waiting["notes"].as_array().unwrap().clone();
    (fx, key, notes)
}

/// Its agent ends with each answer, so what the user writes is checked in
/// their own files.
#[test]
fn the_notes_of_the_projects_chat_are_changed_and_kept_with_no_agent() {
    let (fx, key, notes) = with_waiting_notes();
    let mut changed = notes[0].clone();
    changed["text"] = json!("Look here.");
    let mut secret = notes[1].clone();
    secret["text"] = json!(format!("ghp_{}", "a1B2".repeat(9)));
    let answer = json!({ "keep": [changed, secret], "leave": [] });
    let of = json!({ "id": PROJECT_CHAT, "answer": answer });
    let told = fx.call("memory/answer", &of).unwrap();
    assert_eq!(told["kept"], json!([notes[0]["id"]]), "{told}");
    let why = told["refused"][0]["why"].as_str().unwrap();
    assert!(why.contains("secret"), "{why}");

    // The capsule has the new id of the changed note.
    let named = fx.sup.chats.capsule(&key).unwrap().notes;
    let all = fx.sup.handle_memory_notes(json!({ "repoPath": fx.repo }));
    let all = all.unwrap();
    assert_eq!(all["notes"][0]["text"], "Look here.");
    let (waits, kept) = (&notes[1]["id"], &all["notes"][0]["id"]);
    assert_eq!(json!(named), json!([waits, kept]));
}
