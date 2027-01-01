//! What a turn leaves in the capsule of its chat.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use collective::capsule::{Check, TaskCapsule};
use collective::memory::store::Memory;
use ruvi_harness_sandbox::ExecutionMode;
use serde_json::{Value, json};

use crate::agent_memory_search::tests as search;
use crate::agent_pull_request::TOOL_PROPOSE_PULL_REQUEST;
use crate::agent_zone_c::EXIT_CODE_META;
use crate::agents::AgentSlot;
use crate::backend::{
    AgentBackend, BackendCapabilities, BackendError, CancelHandle, PromptRequest,
    QuotaExhaustedEvent, SessionHandle, SessionOpenRequest, TurnHooks, TurnReport,
};
use crate::chats::ChatKey;
use crate::config::HarnessConfig;
use crate::test_agent::{Fixture, ID, TITLE, fixture, fixture_with_config};
use crate::worktrees::tree_draft::TreeDraft;
use crate::worktrees::{Identity, WorktreeStore, project_key};

type Work = Box<dyn FnMut() -> Result<TurnReport, BackendError> + Send>;

/// An agent whose every turn does the same.
struct Worker(Work);

impl AgentBackend for Worker {
    fn provider_id(&self) -> &'static str {
        "worker"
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
        _: &PromptRequest,
        _: &mut dyn TurnHooks,
    ) -> Result<TurnReport, BackendError> {
        (self.0)()
    }
}

/// Runs one turn in which the agent does `work`, given its slot.
fn turn(
    fx: &Fixture,
    mut work: impl FnMut(&AgentSlot) -> Result<TurnReport, BackendError> + Send + 'static,
) -> Option<TaskCapsule> {
    let (sup, repo): (_, PathBuf) = (fx.sup.clone(), fx.repo.clone());
    let slot = fx.attach_working_agent(Box::new(Worker(Box::new(move || {
        work(&sup.agents.get(&repo, ID).unwrap())
    }))));
    let _ = fx.call("agent/prompt", &json!({ "prompt": "go" }));
    let capsule = fx.sup.chats.capsule(&slot.chat);
    fx.call("agent/stop", &Value::Null).unwrap();
    capsule
}

#[test]
fn a_turn_leaves_its_files_symbols_and_checks() {
    let fx = fixture();
    let capsule = turn(&fx, |slot| {
        fs::write(slot.info.worktree.join("counter.rs"), "fn add() {}\n").unwrap();
        let ended = json!({ "content": [], "_meta": { EXIT_CODE_META: 0 } });
        let edit = json!({ "path": "counter.rs", "qualname": "add" });
        slot.stats
            .record_call("shell_cargo", &json!({ "args": ["test"] }), &ended);
        slot.stats
            .record_call("edit_symbol", &edit, &json!({ "content": [] }));
        Ok(TurnReport::default())
    })
    .unwrap();
    assert_eq!((capsule.goal.as_str(), capsule.turn_count), (TITLE, 1));
    assert_eq!(capsule.changed_files, ["counter.rs"]);
    assert_eq!(capsule.active_symbols, ["counter.rs#add"]);
    let passed = Check {
        command: "cargo test".to_owned(),
        passed: true,
    };
    assert_eq!(capsule.checks, [passed]);
    assert_eq!(capsule.active_provider.as_deref(), Some("claude"));
    assert_eq!(capsule.provider_sessions["claude"], "s-1");
    let [project] = &capsule.attached_repos[..] else {
        panic!("{:?}", capsule.attached_repos);
    };
    assert_eq!(project.repo_id, project_key(&fx.repo));
    assert!(project.base_tree.is_some());
    assert_eq!(project.current_tree, None);

    // The same task goes on, and a file that is undone is no change.
    let next = turn(&fx, |slot| {
        fs::remove_file(slot.info.worktree.join("counter.rs")).unwrap();
        Ok(TurnReport::default())
    })
    .unwrap();
    assert_eq!((&next.task_id, next.turn_count), (&capsule.task_id, 2));
    assert_eq!(next.changed_files, [""; 0]);
    let [project] = &next.attached_repos[..] else {
        panic!("{:?}", next.attached_repos);
    };
    assert!(project.base_tree.is_some());
    assert_eq!(project.base_tree, project.current_tree);
}

/// Only the memory has the text, so a note that is deleted is gone.
#[test]
fn the_notes_of_a_turn_are_named_by_their_ids() {
    let kept = search::fixture(Vec::new(), Ok(search::files(&["src/picker.rs"])));
    let mut fx = fixture();
    fx.notes = Some(Arc::new(kept.notes));
    let title = "How a version goes out";
    let capsule = turn(&fx, move |slot| {
        let note = json!({ "title": title, "text": "Look.", "at": ["docs/steps.md"] });
        let notes = slot.notes.as_ref().unwrap();
        notes.propose(ExecutionMode::Build, &note).unwrap();
        Ok(TurnReport::default())
    })
    .unwrap();
    let notes = fx.notes.as_ref().unwrap();
    let ids = |memory: &mut Memory| {
        let all = memory.notes();
        Ok(all
            .map(|note| note.frontmatter.id.clone())
            .collect::<Vec<_>>())
    };
    assert_eq!(Some(&capsule.notes), notes.memory.with(ids).as_ref());
    assert_eq!(capsule.notes.len(), 1);
    assert!(!serde_json::to_string(&capsule).unwrap().contains(title));
}

/// A note the agent writes during its first turn already names the task.
#[test]
fn the_task_has_its_id_from_the_start_of_the_first_turn() {
    let fx = fixture();
    let (sup, started) = (fx.sup.clone(), Arc::new(Mutex::new(None)));
    let seen = Arc::clone(&started);
    let ended = turn(&fx, move |slot| {
        *seen.lock().unwrap() = sup.chats.capsule(&slot.chat);
        Ok(TurnReport::default())
    })
    .unwrap();
    let started = started.lock().unwrap().take().unwrap();
    assert_eq!((started.goal.as_str(), started.turn_count), (TITLE, 0));
    assert_eq!((ended.task_id, ended.turn_count), (started.task_id, 1));
}

#[test]
fn a_turn_that_failed_still_tells_what_it_changed() {
    let fx = fixture();
    let capsule = turn(&fx, |slot| {
        fs::write(slot.info.worktree.join("half.rs"), "fn").unwrap();
        Err(BackendError::TransportClosed)
    });
    assert_eq!(capsule.unwrap().changed_files, ["half.rs"]);
}

#[test]
fn a_plan_that_ran_out_pauses_the_task_until_the_next_turn() {
    let fx = fixture();
    let out = |_: &AgentSlot| {
        Ok(TurnReport {
            quota_exhausted: Some(QuotaExhaustedEvent {
                provider_id: "claude".to_owned(),
                reason: "the plan is out".to_owned(),
                retry_after_secs: None,
                http_status: None,
                recoverable: false,
                extra_usage: false,
            }),
            ..TurnReport::default()
        })
    };
    let paused = turn(&fx, out).unwrap().paused_reason;
    assert_eq!(paused.as_deref(), Some("the plan is out"));
    let next = turn(&fx, |_| Ok(TurnReport::default())).unwrap();
    assert_eq!(next.paused_reason, None);
}

#[test]
fn with_saved_chats_off_nothing_of_it_is_on_disk() {
    let fx = fixture_with_config(HarnessConfig {
        saved_chats_days: 0,
        ..HarnessConfig::default()
    });
    let slot = fx.attach_working_agent(Box::new(Worker(Box::new(|| Ok(TurnReport::default())))));
    fx.call("agent/prompt", &json!({ "prompt": "go" })).unwrap();
    assert!(fx.sup.chats.capsule(&slot.chat).is_some());
    let mut dirs = vec![fx.tmp.path().join("data/chats")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            assert_ne!(entry.file_name(), "capsule.json");
            if entry.path().is_dir() {
                dirs.push(entry.path());
            }
        }
    }
}

/// Code accepted from another agent is no work of this one.
#[test]
fn accepted_code_is_in_both_trees() {
    let fx = fixture();
    let (repo, data, index) = (
        fx.repo.clone(),
        fx.sup.collective.data_dir().to_owned(),
        fx.tmp.path().join("index"),
    );
    let capsule = turn(&fx, move |slot| {
        let store = WorktreeStore::open(&repo, &data).unwrap();
        let path = &slot.info.worktree;
        let tip = store.tip(path).unwrap();
        let draft = TreeDraft::new(&store, index.clone()).unwrap();
        draft.read(&tip).unwrap();
        draft.put("theirs.rs", None, "fn theirs() {}\n").unwrap();
        let new = WorktreeStore::commit_accepted(&draft, &tip, &identity()).unwrap();
        let branch = store.get(ID).unwrap().branch;
        fs::write(path.join("theirs.rs"), "fn theirs() {}\n").unwrap();
        store.advance(path, &branch, (&tip, &new)).unwrap();
        fs::write(path.join("mine.rs"), "fn mine() {}\n").unwrap();
        Ok(TurnReport::default())
    });
    assert_eq!(capsule.unwrap().changed_files, ["mine.rs"]);
}

fn identity() -> Identity {
    Identity {
        name: "h".to_owned(),
        email: "h@example.invalid".to_owned(),
    }
}

/// The wish for a pull request is of one turn: the next one, or one that
/// failed, has none.
#[test]
fn a_turn_for_a_pull_request_counts_until_the_next_one() {
    let fx = fixture();
    let wishes = || {
        let key = ChatKey::new(&fx.repo, ID).unwrap();
        fx.sup.pull_wishes.take(&key)
    };
    let propose = |slot: &AgentSlot| {
        let (none, noted) = (json!({}), json!({ "content": [] }));
        slot.stats
            .record_call(TOOL_PROPOSE_PULL_REQUEST, &none, &noted);
    };
    let works = move |slot: &AgentSlot| {
        propose(slot);
        Ok(TurnReport::default())
    };
    let fails = move |slot: &AgentSlot| {
        propose(slot);
        Err(BackendError::TransportClosed)
    };
    turn(&fx, works);
    assert!(wishes());
    turn(&fx, fails);
    assert!(!wishes());
    turn(&fx, works);
    turn(&fx, |_| Ok(TurnReport::default()));
    assert!(!wishes());
}
