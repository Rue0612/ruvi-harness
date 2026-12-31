//! A pull request that doesn't fit the user's newest code any more, solved in
//! its chat (decision 0147): before a turn, the agent's files that don't fit
//! become the user's, and the agent puts its change back on top of them.

use std::fmt::Write as _;

use crate::agent_accepted::AcceptedFile;
use crate::agents::AgentSlot;
use crate::chats::ChatKey;
use crate::join::{HoldReason, JoinOutcome};
use crate::supervisor::{RpcError, Supervisor};
use crate::supervisor_accepted::{JoinWork, Miss, Text};
use crate::supervisor_sent::text_here;
use crate::walkthrough::clip;
use crate::worktrees::tree_draft::{TreeDraft, TreeEntry};
use crate::worktrees::{WorktreeError, WorktreeStore};

/// Opens what the agent is told.
const HEADER: &str = "The project's newest code changed the same places as your pull request, so \
the two don't fit any more. These files are now as the user has them, without your change:";
/// What the agent has to do, before the change that it made.
const TASK: &str = "First, put your change back into them, on top of what is there now. Keep what \
the newest code does. The user reviews it, and it goes to the same pull request. \
This is what the pull request changed in them:";
/// Most characters of that change.
const MAX_CHANGE_CHARS: usize = 40_000;

/// Texts of the project, and how they join.
trait Texts {
    /// What the user has on disk; an error is a file that can't be read.
    fn here(&self, path: &str) -> Result<Text, String>;
    /// What the user's last commit has.
    fn committed(&mut self, path: &str) -> Result<Text, String>;
    /// Whether the change from the first text to the third can't join the
    /// second one, because both changed the same places.
    fn clash(&mut self, path: &str, sides: [Option<&str>; 3]) -> Result<bool, String>;
}

/// The files of `sent` whose change doesn't fit the user's committed code,
/// with that code as their `after`. The user's own edits that are in no commit
/// are no reason: the pull request has nothing of them.
fn outdated(sent: &[AcceptedFile], texts: &mut impl Texts) -> Result<Vec<AcceptedFile>, String> {
    let mut found = Vec::new();
    for file in sent {
        let Ok(here) = texts.here(&file.path) else {
            continue;
        };
        if here == file.before || here == file.after || texts.committed(&file.path)? != here {
            continue;
        }
        let sides = [
            file.before.as_deref(),
            here.as_deref(),
            file.after.as_deref(),
        ];
        if texts.clash(&file.path, sides)? {
            found.push(AcceptedFile {
                after: here,
                ..file.clone()
            });
        }
    }
    Ok(found)
}

/// The real ones, read through a draft that holds the user's last commit.
struct Project<'a, W> {
    store: &'a WorktreeStore,
    draft: &'a TreeDraft<'a>,
    joiner: W,
}

/// Joins texts, and says whether they clash.
trait Clashes: JoinWork {
    fn clash(&self, path: &str, sides: [Option<&str>; 3]) -> Result<bool, String>;
}

impl<R: crate::git_reader::ObjectReader> Clashes for crate::supervisor_join::Joiner<R> {
    fn clash(&self, path: &str, sides: [Option<&str>; 3]) -> Result<bool, String> {
        Ok(match self.join_texts(path, sides).map_err(why)? {
            // A turn can do nothing about the first two.
            JoinOutcome::Held(why) => !matches!(why, HoldReason::Binary | HoldReason::TooLarge),
            JoinOutcome::Joined { .. } | JoinOutcome::Deleted => false,
        })
    }
}

impl<W: Clashes> Texts for Project<'_, W> {
    fn here(&self, path: &str) -> Result<Text, String> {
        text_here(self.store.repo_root(), path)
    }

    fn committed(&mut self, path: &str) -> Result<Text, String> {
        text_in(self.draft, &mut self.joiner, path)
    }

    fn clash(&mut self, path: &str, sides: [Option<&str>; 3]) -> Result<bool, String> {
        Clashes::clash(&self.joiner, path, sides)
    }
}

/// What `draft` has at `path`. A link or a submodule is no text.
fn text_in(draft: &TreeDraft<'_>, work: &mut impl JoinWork, path: &str) -> Result<Text, String> {
    let entry = draft.entry(path).map_err(git)?;
    let Some(entry) = entry.filter(TreeEntry::is_plain) else {
        return Ok(None);
    };
    match work.blob(entry.blob) {
        Ok(text) => Ok(Some(text)),
        Err(Miss::Held) => Ok(None),
        Err(Miss::Later(why)) => Err(why),
    }
}

/// What git said.
#[expect(clippy::needless_pass_by_value, reason = "what `map_err` takes")]
fn git(err: WorktreeError) -> String {
    err.to_string()
}

fn why((_, why): RpcError) -> String {
    why
}

impl Supervisor {
    /// Gives the agent in `slot` the user's files that its pull request
    /// doesn't fit any more, and answers what it has to know of them. Only
    /// while the user has reviewed all its work: none of it gets lost.
    pub(crate) fn bring_newest(&self, slot: &AgentSlot) -> Option<String> {
        self.try_bring_newest(slot).unwrap_or_else(|why| {
            let id = &slot.info.id;
            eprintln!("ruvi-harnessd: agent `{id}` did not get the newest code: {why}");
            None
        })
    }

    fn try_bring_newest(&self, slot: &AgentSlot) -> Result<Option<String>, String> {
        let (id, root) = (&slot.info.id, &slot.info.repo_root);
        let key = ChatKey::new(root, id).map_err(|err| err.to_string())?;
        let Some(mut sent) = self.sent(&key) else {
            return Ok(None);
        };
        let same = |file: &AcceptedFile| {
            text_here(root, &file.path).is_ok_and(|here| here == file.before || here == file.after)
        };
        if sent.files.iter().all(same) {
            return Ok(None);
        }
        let store = WorktreeStore::open(root, self.collective.data_dir()).map_err(git)?;
        let draft = TreeDraft::new(&store, self.free_index(&store)).map_err(git)?;
        draft.read(&store.head().map_err(git)?).map_err(git)?;
        let joiner = self.joiner(self.shared_store_reader(&store)).map_err(why)?;
        let mut project = Project {
            store: &store,
            draft: &draft,
            joiner,
        };
        let newest = outdated(&sent.files, &mut project)?;
        if newest.is_empty() || !self.is_reviewed(&store, id)? {
            return Ok(None);
        }
        let tip = || store.tip(&slot.info.worktree).map_err(git);
        draft.read(&tip()?).map_err(git)?;
        let mut files = newest.clone();
        for file in &mut files {
            file.before = text_in(&draft, &mut project.joiner, &file.path)?;
        }
        if let Some(why) = slot.accepted.deliver_now(&files).problem {
            return Err(why);
        }
        // One that the agent's own files refused stays as it was.
        draft.read(&tip()?).map_err(git)?;
        files.retain(|file| {
            text_in(&draft, &mut project.joiner, &file.path).is_ok_and(|text| text == file.after)
        });
        if files.is_empty() {
            return Ok(None);
        }
        let brought = |path: &str| files.iter().any(|file| file.path == path);
        let (solving, rest): (Vec<_>, Vec<_>) =
            sent.files.into_iter().partition(|file| brought(&file.path));
        let change = self.change_of(&store, &draft, &solving)?;
        sent.files = rest;
        for file in solving {
            if !sent.solving.contains(&file.path) {
                sent.solving.push(file.path);
            }
        }
        self.chats
            .keep_sent(&key, &sent)
            .map_err(|err| err.to_string())?;
        Ok(Some(told(&files, &change)))
    }

    /// Whether the user has reviewed all that agent `id` did.
    fn is_reviewed(&self, store: &WorktreeStore, id: &str) -> Result<bool, String> {
        let worktree = store.get(id).map_err(git)?;
        let range = store.review_range(id).map_err(git)?;
        let done = self.review_base(store, id, &range).map_err(why)?;
        let waits = store
            .has_work_after(done.as_str(), &worktree.branch)
            .map_err(git)?;
        Ok(!waits && !store.has_uncommitted(&worktree).map_err(git)?)
    }

    /// What `files` changed, as `git diff` shows it.
    fn change_of(
        &self,
        store: &WorktreeStore,
        draft: &TreeDraft<'_>,
        files: &[AcceptedFile],
    ) -> Result<String, String> {
        let on = store.head().map_err(git)?;
        let mut commits = Vec::new();
        for after in [false, true] {
            draft.read(&on).map_err(git)?;
            for file in files {
                let text = if after { &file.after } else { &file.before };
                match text {
                    Some(text) => draft.replace(&file.path, text),
                    None => draft.remove(&file.path),
                }
                .map_err(git)?;
            }
            let commit = WorktreeStore::commit_accepted(draft, &on, &self.config.identity());
            commits.push(commit.map_err(git)?);
        }
        store.change_between(&commits[0], &commits[1]).map_err(git)
    }
}

/// What the agent is told of `files`, which had `change`.
fn told(files: &[AcceptedFile], change: &str) -> String {
    let mut text = format!("{HEADER}\n");
    for file in files {
        let clean = |c: char| if c.is_control() { '?' } else { c };
        let path: String = file.path.chars().map(clean).collect();
        let gone = if file.after.is_none() {
            " (deleted)"
        } else {
            ""
        };
        let _ = writeln!(text, "- {path}{gone}");
    }
    let _ = write!(text, "{TASK}\n{}\n", clip(change, MAX_CHANGE_CHARS));
    text
}

#[cfg(test)]
#[path = "supervisor_newest_tests.rs"]
mod tests;
