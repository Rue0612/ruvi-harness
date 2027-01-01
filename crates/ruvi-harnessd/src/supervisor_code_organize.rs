//! `code/organize`, `code/organize_stop` and `code/keep_folders`: other
//! folders for the parts of a program on the code map (harness decision
//! `0115`). They are only suggested; the user keeps them.
//!
//! The agent that is asked works as in the project's chat: it reads a copy
//! of the user's files, takes no place of the others, and ends with its
//! answer. Nothing of it stays, its chat included.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

use collective::cartography::parts::{Parts, programs};
use collective::team::suggest::folders::Folders;
use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::AgentSlot;
use crate::chats::{ChatKey, Hold};
use crate::code_organize::{ORGANIZER, again, check, folders_of, question};
use crate::git_reader::ObjectId;
use crate::models::ModelChoice;
use crate::organizing::Request;
use crate::project_chat::Answer;
use crate::supervisor::leases::turn_text;
use crate::supervisor::{
    AGENT_ERROR, CANCELLED, CHAT_ERROR, INTERNAL_ERROR, INVALID_PARAMS, RpcError, RpcResult,
    Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_agent::AgentPromptParams;
use crate::supervisor_code_map::{CodeLinks, about, shown_folders};
use crate::supervisor_project_chat::{empty_chat, no_agent};
use crate::supervisor_start::Reads;
use crate::worktrees::WorktreeStore;

/// How often the agent may answer, so that one slip costs no new start.
const TRIES: usize = 2;
const NO_PROGRAM: &str = "that program has no parts any more: open the map again";
const NO_WORDS: &str = "say how to organize the folders";
const STOPPED: &str = "stopped";

/// What puts the parts in folders.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum How {
    /// The links of the code and its history. Asks no agent.
    Links,
    /// An agent, by the job of each part.
    Jobs,
    /// An agent, as the user says.
    Words,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrganizeParams {
    repo_path: PathBuf,
    /// The program, by its directory.
    dir: String,
    how: How,
    /// What the user says, for [`How::Words`].
    #[serde(default)]
    words: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StopParams {
    repo_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeepParams {
    repo_path: PathBuf,
    dir: String,
    folders: Folders,
}

impl Supervisor {
    /// Answers `{ folders, by }`: the parts in each folder, and the agent
    /// that chose them, `null` when none was asked. Saves nothing.
    pub(crate) fn handle_code_organize(&self, params: Value) -> RpcResult {
        let req: OrganizeParams = parse_params(params)?;
        let words = (req.how == How::Words).then_some(req.words.trim());
        if words == Some("") {
            return Err((INVALID_PARAMS, NO_WORDS.to_owned()));
        }
        let store = self.code_store(&req.repo_path)?;
        let key = ChatKey::new(store.repo_root(), ORGANIZER).map_err(err_code(CHAT_ERROR))?;
        // From here on, a stop reaches it.
        let request = self.organizing.enter(&key);
        let fail = |err: String| (INTERNAL_ERROR, err);
        let head = store.head().map_err(|err| fail(err.to_string()))?;
        let commit = ObjectId::parse(&head).map_err(|err| fail(err.to_string()))?;
        let graph = self.links_at(&store.objects(), commit).map_err(fail)?;
        let graph = graph.graph();
        let mut found = programs(&graph, None);
        found.retain(|dir, _| *dir == req.dir);
        let mut reader = self.shared_store_reader(&store);
        if req.how == How::Links {
            let parts = found.get(&req.dir).ok_or_else(no_program)?;
            let folders = CodeLinks::of(&mut reader, commit, &graph).folders_of(parts);
            return Ok(json!({ "folders": shown_folders(&folders), "by": null }));
        }
        let about = about(&mut reader, commit, &found).map_err(fail)?;
        let parts = found.get(&req.dir).ok_or_else(no_program)?;
        let now = self.saved_places(&store).folders_of(&req.dir);
        let asked = question(parts, &about, &now, words);
        let (folders, agent) = self.ask_organizer((&store, &key), &request, parts, asked)?;
        Ok(json!({ "folders": shown_folders(&folders), "by": agent }))
    }

    /// Ends every [`Self::handle_code_organize`] of the project, also one
    /// whose agent didn't start yet.
    pub(crate) fn handle_code_organize_stop(&self, params: Value) -> RpcResult {
        let req: StopParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        let key = ChatKey::new(&root, ORGANIZER).map_err(err_code(CHAT_ERROR))?;
        self.organizing.stop(&key);
        self.project_chats.stop(&key);
        Ok(json!({}))
    }

    /// The user keeps these folders.
    pub(crate) fn handle_code_keep_folders(&self, params: Value) -> RpcResult {
        let req: KeepParams = parse_params(params)?;
        check(&req.folders).map_err(err_code(INVALID_PARAMS))?;
        let store = self.code_store(&req.repo_path)?;
        let places = self.saved_places(&store);
        let kept = places.keep_folders(&req.dir, req.folders);
        if !kept.map_err(err_code(INTERNAL_ERROR))? {
            return Err(no_program());
        }
        Ok(json!({}))
    }

    /// Has an agent answer `asked` about `parts`: the folders, and its name.
    fn ask_organizer(
        &self,
        (store, key): (&WorktreeStore, &ChatKey),
        request: &Request<'_>,
        parts: &Parts,
        asked: String,
    ) -> Result<(Folders, String), RpcError> {
        let turn = self.project_chats.turn(key);
        // It guards no data, so a panic elsewhere left nothing half done.
        let _one = turn.lock().unwrap_or_else(PoisonError::into_inner);
        let choice = self.project_chat_ai().ok_or_else(no_agent)?;
        let agent = choice.agent.clone();
        let answer = self.project_chats.answer(key, None);
        // A stop from now on ends the answer.
        if request.is_stopped() {
            return Err((CANCELLED, STOPPED.to_owned()));
        }
        let answered = self.start_organizer(store, key, choice).and_then(|slot| {
            let slot = Arc::new(slot);
            answer.has(&slot);
            self.organize(&slot, &answer, parts, asked)
        });
        let stopped = answer.is_cancelled();
        // Its files go only once nothing uses them.
        drop(answer);
        self.forget_organizer(store, key);
        if stopped {
            return Err((CANCELLED, STOPPED.to_owned()));
        }
        answered.map(|folders| (folders, agent))
    }

    fn start_organizer(
        &self,
        store: &WorktreeStore,
        key: &ChatKey,
        choice: ModelChoice,
    ) -> Result<AgentSlot, RpcError> {
        let config = self.agent_config(&choice.agent)?;
        let saved = self.saved_start(store).map_err(err_code(WORKTREE_ERROR))?;
        // From here on, no cleanup takes its files.
        let hold = self.chats.hold(key).map_err(err_code(CHAT_ERROR))?;
        let worktree = self.files_to_read(store, ORGANIZER, &saved)?;
        let chat = empty_chat(ORGANIZER, choice);
        self.start_reading(
            (store, &worktree, &config),
            hold,
            &chat,
            (&saved, Reads::files()),
        )
    }

    /// Asks until the answer has every part once, [`TRIES`] times at most.
    fn organize(
        &self,
        slot: &AgentSlot,
        answer: &Answer<'_>,
        parts: &Parts,
        asked: String,
    ) -> Result<Folders, RpcError> {
        let mut prompt = asked;
        let mut tries = 1;
        loop {
            let turn = self.run_turn(
                slot,
                AgentPromptParams {
                    repo_path: slot.info.repo_root.clone(),
                    id: ORGANIZER.to_owned(),
                    prompt,
                    mode: Some(ExecutionMode::Plan),
                    // It reads, and never acts.
                    confirm: false,
                    keep: false,
                    cancelled: Some(Arc::clone(&answer.cancelled)),
                    message: None,
                    goal: None,
                    diagnostics: None,
                    marked: Vec::new(),
                    images: Vec::new(),
                },
                None,
                false,
            )?;
            self.refuse_cut(slot, &turn)?;
            match folders_of(&turn_text(&turn.report), parts) {
                Ok(folders) => return Ok(folders),
                Err(problem) if tries < TRIES => prompt = again(&problem),
                Err(problem) => {
                    let agent = &slot.info.backend;
                    let why = format!("the folders of {agent} don't fit the code: {problem}");
                    return Err((AGENT_ERROR, why));
                }
            }
            tries += 1;
        }
    }

    /// Deletes what the agent left: its chat, its memory and its copy of the
    /// files. What can't go now goes the next time, or with the cleanup.
    fn forget_organizer(&self, store: &WorktreeStore, key: &ChatKey) {
        let tell = |err: String| eprintln!("ruvi-harnessd: the agent of the code map: {err}");
        let deleted = self.chats.hold(key).and_then(|hold: Hold| {
            self.chats.delete(&hold)?;
            Ok(hold)
        });
        if let Err(err) = deleted {
            tell(err.to_string());
        }
        if store.get(ORGANIZER).is_ok()
            && let Err(err) = store.remove(ORGANIZER, true)
        {
            tell(err.to_string());
        }
    }
}

fn no_program() -> RpcError {
    (INVALID_PARAMS, NO_PROGRAM.to_owned())
}
