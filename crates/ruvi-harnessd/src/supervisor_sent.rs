//! Accepted code that went to a pull request, for the next review of its
//! chat (decision 0147): it is not in the user's files, so the review and its
//! proofs count it on top of them until it is.

use std::io;
use std::path::Path;

use ruvi_harness_sandbox::plain_file::read_small_text;

use crate::agent_accepted::AcceptedFile;
use crate::agent_surgical::confined;
use crate::chats::ChatKey;
use crate::chats::sent::SentCode;
use crate::git_reader::ObjectReader;
use crate::join::JoinOutcome;
use crate::review::MAX_REVIEW_BYTES;
use crate::supervisor::{REVIEW_ERROR, RpcError, Supervisor, WORKTREE_ERROR, err_code};
use crate::supervisor_accepted::{JoinWork, Miss, settle};
use crate::supervisor_join::Joiner;
use crate::supervisor_joined::Held;
use crate::worktrees::photo::Photo;
use crate::worktrees::{WorktreeError, WorktreeStore};

/// Why a file can't be tested.
const DOES_NOT_FIT: &str = "what the pull request changed doesn't fit your file";

impl Supervisor {
    /// The code of agent `id` that a pull request has and the user's files
    /// don't. What they have by now, after a merge and a pull, is forgotten.
    /// The answer has no files once, when that was all of it.
    pub(crate) fn sent_not_here(&self, store: &WorktreeStore, id: &str) -> Option<SentCode> {
        let key = ChatKey::new(store.repo_root(), id).ok()?;
        let mut sent = self.sent(&key)?;
        let before = sent.files.len();
        // Made only when a file needs it: it takes the indexer's helper.
        let mut joiner = None;
        sent.files.retain(|file| {
            let Ok(here) = text_here(store.repo_root(), &file.path) else {
                return true;
            };
            if here == file.after {
                return false;
            }
            if here == file.before {
                return true;
            }
            let joiner = joiner.get_or_insert_with(|| self.joiner(self.shared_store_reader(store)));
            !joiner
                .as_ref()
                .is_ok_and(|joiner| changes_nothing(joiner, file, here.as_deref()))
        });
        if sent.files.len() != before
            && let Err(err) = self.chats.keep_sent(&key, &sent)
        {
            eprintln!("ruvi-harnessd: chat `{id}`: {err}");
        }
        Some(sent)
    }

    /// The files that a pull request of agent `id`'s chat has.
    pub(crate) fn sent_files(&self, store: &WorktreeStore, id: &str) -> Vec<AcceptedFile> {
        let key = ChatKey::new(store.repo_root(), id).ok();
        let sent = key.and_then(|key| self.sent(&key));
        sent.map(|sent| sent.files).unwrap_or_default()
    }

    /// What is kept for the chat `key`. A damaged file must not stop its
    /// reviews: they start from the user's files then.
    pub(crate) fn sent(&self, key: &ChatKey) -> Option<SentCode> {
        self.chats.sent(key).unwrap_or_else(|err| {
            let id = key.id();
            eprintln!("ruvi-harnessd: the pull request of chat `{id}` can't be read: {err}");
            None
        })
    }

    /// `files`, a commit of `photo`, with the code of `sent` that it lacks,
    /// as another commit there. When a file can't be joined, answers those.
    pub(crate) fn with_sent<R: ObjectReader>(
        &self,
        photo: &Photo<'_>,
        joiner: &mut Joiner<R>,
        files: String,
        sent: &[AcceptedFile],
    ) -> Result<Result<String, Vec<Held>>, RpcError> {
        if sent.is_empty() {
            return Ok(Ok(files));
        }
        let git = |err: WorktreeError| err_code(WORKTREE_ERROR)(err);
        let draft = photo.draft().map_err(git)?;
        draft.read(&files).map_err(git)?;
        let mut held = Vec::new();
        for file in sent {
            let entry = draft.entry(&file.path).map_err(git)?;
            if entry.as_ref().is_some_and(|entry| !entry.is_plain()) {
                held.push((file.path.clone(), DOES_NOT_FIT.to_owned()));
                continue;
            }
            let here = entry.as_ref().map(|entry| joiner.blob(entry.blob));
            let text = here.transpose().and_then(|here| {
                let mut join =
                    |path: &str, sides: [Option<&str>; 3]| JoinWork::join(joiner, path, sides);
                settle(&mut join, file, here.as_deref())
            });
            let mode = entry.as_ref().map(|entry| entry.mode.as_str());
            match text {
                Ok(Some(text)) => draft.put(&file.path, mode, &text).map_err(git)?,
                Ok(None) => draft.remove(&file.path).map_err(git)?,
                Err(Miss::Held) => held.push((file.path.clone(), DOES_NOT_FIT.to_owned())),
                Err(Miss::Later(why)) => return Err((REVIEW_ERROR, why)),
            }
        }
        if !held.is_empty() {
            return Ok(Err(held));
        }
        Photo::commit(&draft, &files, &self.config.identity())
            .map(Ok)
            .map_err(git)
    }
}

/// Whether `here`, the user's text, has the change of `file` already.
fn changes_nothing<R: ObjectReader>(
    joiner: &Joiner<R>,
    file: &AcceptedFile,
    here: Option<&str>,
) -> bool {
    let sides = [file.before.as_deref(), here, file.after.as_deref()];
    match joiner.join_texts(&file.path, sides) {
        Ok(JoinOutcome::Joined { text, .. }) => Some(text.as_str()) == here,
        Ok(JoinOutcome::Deleted) => here.is_none(),
        Ok(JoinOutcome::Held(_)) | Err(_) => false,
    }
}

/// The text the user has on disk at `path`, or none without a file.
pub(crate) fn text_here(root: &Path, path: &str) -> Result<Option<String>, String> {
    // A link could lead out of the project.
    if confined(root, path)? != path {
        return Err(format!("`{path}` is behind a link"));
    }
    match read_small_text(&root.join(path), MAX_REVIEW_BYTES) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

#[cfg(test)]
#[path = "supervisor_sent_tests.rs"]
mod tests;
