//! `agent/accepted`: brings the code the user just accepted from one agent
//! to the others that run (`docs/collective-design.md` §8, decision 0041).
//!
//! Only the change travels, joined into each agent's own files: the rest of
//! the user's text, such as edits of their own around it, never does.

use std::fmt::{self, Write as _};
use std::path::PathBuf;
use std::sync::Arc;

use collective::surgical::news::changed_symbols;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_accepted::{AcceptedFile, Deliver, Delivered};
use crate::agent_file_create::FileCreator as _;
use crate::agent_surgical::SurgicalReads;
use crate::agent_surgical_edit::{FileWriter as _, ZoneCWriter};
use crate::agent_zone_c::{NOT_STARTED, ZoneCCommand};
use crate::cartography::RUST_SOURCE_SUFFIX;
use crate::git_reader::{ObjectId, ObjectReader};
use crate::join::JoinOutcome;
use crate::review::MAX_REVIEW_FILES;
use crate::supervisor::{
    INVALID_PARAMS, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_join::{BlobSide, Joiner};
use crate::walkthrough::{Runs, runs_by_path};
use crate::worktrees::tree_draft::TreeDraft;
use crate::worktrees::{AgentGit, AgentWorktree, Identity, WorktreeError, WorktreeStore};

/// Added to an agent's id to name the index its branch is put together in.
const INDEX_SUFFIX: &str = ".accepted-index";
/// Opens what the agent is told.
const NEWS_HEADER: &str = "The user accepted other work in this project. It is in your files now, \
and it is not part of your change:";
/// Opens the files the agent did not get.
const HELD_HEADER: &str = "The user also accepted changes that were not added to your files, \
because they do not fit with what is there. Keep to your task: \
the review joins them, except where both changed the same lines:";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcceptedParams {
    repo_path: PathBuf,
    /// The agent whose work it is, which has it already.
    id: String,
    files: Vec<AcceptedFile>,
}

impl Supervisor {
    /// Gives `files` to the other running agents of the project, each at its
    /// next step. Answers how many.
    pub(crate) fn handle_agent_accepted(&self, params: Value) -> RpcResult {
        let mut req: AcceptedParams = parse_params(params)?;
        if req.files.len() > MAX_REVIEW_FILES {
            let problem = format!("too many files (max {MAX_REVIEW_FILES})");
            return Err((INVALID_PARAMS, problem));
        }
        req.files.retain(|file| !waits_for_a_start(&file.path));
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let others = self.agents.others(store.repo_root(), &req.id);
        for slot in &others {
            slot.accepted.add(&req.files);
        }
        Ok(json!({ "agents": others.len() }))
    }
}

/// Whether agents take `path` as orders or settings when they start: a new
/// version never reaches one that runs.
pub(crate) fn waits_for_a_start(path: &str) -> bool {
    matches!(
        runs_by_path(path),
        Some(Runs::AgentText | Runs::AgentSettings)
    )
}

/// The files of one agent, as its own sandbox sees them.
trait AgentFiles {
    /// The text at `path`, or none without a file.
    fn read(&self, path: &str) -> Result<Option<String>, String>;
    /// Puts `new` at `path`, where `old` is now; no text means no file.
    fn put(&self, path: &str, old: Option<&str>, new: Option<&str>) -> Result<(), String>;
}

/// The files in the agent's Zone C.
#[derive(Debug)]
struct ZoneFiles {
    reads: Arc<SurgicalReads>,
    writer: ZoneCWriter,
}

impl AgentFiles for ZoneFiles {
    fn read(&self, path: &str) -> Result<Option<String>, String> {
        if self.reads.new_path(path).is_ok() {
            return Ok(None);
        }
        let read = self.reads.file(&json!({ "path": path }));
        read.map(|(_, text)| Some(text))
    }

    fn put(&self, path: &str, old: Option<&str>, new: Option<&str>) -> Result<(), String> {
        // The agent's own editor may have written since the join.
        if self.read(path)?.as_deref() != old {
            return Err(format!("`{path}` changed meanwhile"));
        }
        match (old, new) {
            (Some(_), Some(text)) => self.writer.write(path, text.as_bytes()),
            (None, Some(text)) => self.writer.create(path, text.as_bytes()),
            (Some(_), None) => self.writer.remove(path),
            (None, None) => Ok(()),
        }
    }
}

/// Why one file did not get its change.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Miss {
    /// It never will.
    Held,
    /// It may work later.
    Later(String),
}

/// A line for the agent from its files' reads and writes: a command that did
/// not start says nothing about the file.
fn miss(why: String) -> Miss {
    if why.contains(NOT_STARTED) || why.ends_with("meanwhile") {
        Miss::Later(why)
    } else {
        Miss::Held
    }
}

/// A file's text, or none without a file.
pub(crate) type Text = Option<String>;
/// Joins the change from the first text to the third into the second. The
/// inner error is a file that can't be joined.
pub(crate) type Join<'a> = dyn FnMut(&str, [Option<&str>; 3]) -> Result<Text, Miss> + 'a;

/// `current` with the change of `file`.
pub(crate) fn settle(
    join: &mut Join<'_>,
    file: &AcceptedFile,
    current: Option<&str>,
) -> Result<Text, Miss> {
    let (before, after) = (file.before.as_deref(), file.after.as_deref());
    if current == before || current == after {
        return Ok(file.after.clone());
    }
    join(&file.path, [before, current, after])
}

/// Brings accepted code to one agent.
pub(crate) struct Delivery {
    supervisor: Supervisor,
    worktree: AgentWorktree,
    git: AgentGit,
    files: ZoneFiles,
}

impl fmt::Debug for Delivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Delivery")
            .field("worktree", &self.worktree)
            .finish_non_exhaustive()
    }
}

impl Delivery {
    /// Writes in `zone`, the sandbox of the agent in `worktree`, and tells
    /// it about what it read through `reads`.
    pub(crate) fn new(
        supervisor: Supervisor,
        worktree: AgentWorktree,
        git: AgentGit,
        zone: &Arc<ZoneCCommand>,
        reads: &Arc<SurgicalReads>,
    ) -> Self {
        Self {
            supervisor,
            worktree,
            git,
            files: ZoneFiles {
                reads: Arc::clone(reads),
                writer: ZoneCWriter {
                    zone: Arc::clone(zone),
                },
            },
        }
    }

    /// What the agent read of `path` that is not the same in `new`.
    fn read_before(&self, path: &str, old: Option<&str>, new: Option<&str>) -> String {
        let (reads, shown) = (&self.files.reads, self.files.reads.shown());
        if !path.ends_with(RUST_SOURCE_SUFFIX) || !shown.has(path) {
            return String::new();
        }
        let (old, new) = (old.unwrap_or_default(), new.unwrap_or_default());
        // Without its symbols the file is still named.
        let (Ok(old_symbols), Ok(new_symbols)) =
            (reads.symbols_of(path, old), reads.symbols_of(path, new))
        else {
            return String::new();
        };
        let was_shown = |line: &str| shown.has_line(path, line);
        changed_symbols((&old_symbols, old), (&new_symbols, new), was_shown)
            .iter()
            .map(|symbol| {
                if let Some(after) = &symbol.after {
                    // The agent knows this one from now on.
                    shown.note(path, after);
                }
                symbol.render()
            })
            .collect()
    }
}

impl Delivery {
    fn try_deliver(&self, files: &[AcceptedFile], done: &mut Done) -> Result<(), String> {
        let text = |(_, why): RpcError| why;
        let git = |err: WorktreeError| err.to_string();
        let AgentWorktree { path, branch, .. } = &self.worktree;
        let store =
            WorktreeStore::open(path, self.supervisor.collective.data_dir()).map_err(git)?;
        let index = format!("{}{INDEX_SUFFIX}", self.worktree.id);
        let index = self.supervisor.agents_dir(&store).join(index);
        let reader = self.supervisor.shared_store_reader(&store);
        let mut joiner = self.supervisor.joiner(reader).map_err(text)?;
        let on = Branch {
            store: &store,
            worktree: &self.worktree,
            index,
            identity: self.supervisor.config.identity(),
        };
        put_all(&on, &self.files, &mut joiner, files, done)?;
        store.sync_agent_git(path, branch, &self.git).map_err(git)
    }
}

impl Deliver for Delivery {
    fn deliver(&self, files: &[AcceptedFile]) -> Delivered {
        let mut done = Done::default();
        let problem = self.try_deliver(files, &mut done).err();
        Delivered {
            news: done.news(|file| {
                self.read_before(&file.path, file.old.as_deref(), file.new.as_deref())
            }),
            done: done.count,
            problem,
        }
    }
}

/// Reads blobs and joins texts.
pub(crate) trait JoinWork {
    fn blob(&mut self, blob: ObjectId) -> Result<String, Miss>;
    fn join(&mut self, path: &str, sides: [Option<&str>; 3]) -> Result<Text, Miss>;
}

impl<R: ObjectReader> JoinWork for Joiner<R> {
    fn blob(&mut self, blob: ObjectId) -> Result<String, Miss> {
        match self.read(Some(blob)) {
            Ok(BlobSide::Bytes(bytes)) => String::from_utf8(bytes).map_err(|_| Miss::Held),
            Ok(BlobSide::Absent | BlobSide::TooLarge) => Err(Miss::Held),
            Err((_, why)) => Err(Miss::Later(why)),
        }
    }

    fn join(&mut self, path: &str, sides: [Option<&str>; 3]) -> Result<Text, Miss> {
        match self.join_texts(path, sides) {
            Ok(JoinOutcome::Joined { text, .. }) => Ok(Some(text)),
            Ok(JoinOutcome::Deleted) => Ok(None),
            Ok(JoinOutcome::Held(_)) => Err(Miss::Held),
            Err((_, why)) => Err(Miss::Later(why)),
        }
    }
}

/// An agent's branch.
struct Branch<'a> {
    store: &'a WorktreeStore,
    worktree: &'a AgentWorktree,
    /// Where its next commit is put together.
    index: PathBuf,
    identity: Identity,
}

/// A file the agent sees change.
#[derive(Debug, PartialEq, Eq)]
struct Changed {
    path: String,
    old: Text,
    new: Text,
}

/// How far a delivery got.
#[derive(Debug, Default, PartialEq, Eq)]
struct Done {
    changed: Vec<Changed>,
    held: Vec<String>,
    /// The files dealt with, on the agent's branch too.
    count: usize,
}

impl Done {
    /// What the agent is told; `read_before` adds lines to a file. Nothing
    /// when it sees no difference.
    fn news(&self, read_before: impl Fn(&Changed) -> String) -> String {
        let mut text = String::new();
        if !self.changed.is_empty() {
            let _ = writeln!(text, "{NEWS_HEADER}");
        }
        for file in &self.changed {
            let _ = writeln!(text, "- {}", shown(&file.path));
            text.push_str(&read_before(file));
        }
        if !self.held.is_empty() {
            let _ = writeln!(text, "{HELD_HEADER}");
        }
        for path in &self.held {
            let _ = writeln!(text, "- {}", shown(path));
        }
        text
    }
}

/// `path` on one line.
fn shown(path: &str) -> String {
    let clean = |c: char| if c.is_control() { '?' } else { c };
    path.chars().map(clean).collect()
}

/// Puts `files` into the agent's files, and commits the same change on its
/// branch, by itself. The files go first: if the rest fails, the agent's work
/// has the accepted code in it, and never takes it back out.
fn put_all(
    branch: &Branch<'_>,
    agent: &impl AgentFiles,
    work: &mut impl JoinWork,
    files: &[AcceptedFile],
    done: &mut Done,
) -> Result<(), String> {
    let git = |err: WorktreeError| err.to_string();
    let Branch {
        store, worktree, ..
    } = branch;
    let tip = store.tip(&worktree.path).map_err(git)?;
    let draft = TreeDraft::new(store, branch.index.clone()).map_err(git)?;
    draft.read(&tip).map_err(git)?;
    let (mut count, mut later) = (0, None);
    for file in files {
        match put_one(&draft, agent, work, file) {
            Ok(Some(changed)) => done.changed.push(changed),
            Ok(None) => {}
            Err(Miss::Held) => done.held.push(file.path.clone()),
            Err(Miss::Later(why)) => {
                // A later change of this file builds on it, so all wait. What
                // is in the agent's files goes on its branch now.
                later = Some(why);
                break;
            }
        }
        count += 1;
    }
    let new = WorktreeStore::commit_accepted(&draft, &tip, &branch.identity).map_err(git)?;
    if !store.same_files(&tip, &new).map_err(git)? {
        store
            .advance(&worktree.path, &worktree.branch, (&tip, &new))
            .map_err(git)?;
    }
    done.count = count;
    later.map_or(Ok(()), Err)
}

/// Puts one file into the agent's files and `draft`, its branch. Answers how
/// the agent sees it change, if it does.
fn put_one(
    draft: &TreeDraft<'_>,
    agent: &impl AgentFiles,
    work: &mut impl JoinWork,
    file: &AcceptedFile,
) -> Result<Option<Changed>, Miss> {
    let git = |err: WorktreeError| Miss::Later(err.to_string());
    let path = &file.path;
    let entry = draft.entry(path).map_err(git)?;
    if entry.as_ref().is_some_and(|entry| !entry.is_plain()) {
        return Err(Miss::Held);
    }
    let committed = entry.as_ref().map(|e| work.blob(e.blob)).transpose()?;
    let old = agent.read(path).map_err(miss)?;
    let mut join = |path: &str, sides: [Option<&str>; 3]| work.join(path, sides);
    let new = settle(&mut join, file, old.as_deref())?;
    let on_branch = if committed == old {
        new.clone()
    } else {
        settle(&mut join, file, committed.as_deref())?
    };
    if new != old {
        agent
            .put(path, old.as_deref(), new.as_deref())
            .map_err(miss)?;
    }
    if on_branch != committed {
        let mode = entry.as_ref().map(|entry| entry.mode.as_str());
        match &on_branch {
            Some(text) => draft.put(path, mode, text),
            None => draft.remove(path),
        }
        .map_err(git)?;
    }
    Ok((new != old).then(|| Changed {
        path: path.clone(),
        old,
        new,
    }))
}

#[cfg(test)]
#[path = "supervisor_accepted_tests.rs"]
mod tests;
