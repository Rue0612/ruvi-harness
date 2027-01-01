//! The accepted code of each chat that went to its pull request (decision
//! 0147, Ruvi's decision 0122). It is not in the user's files, so the chat's
//! next reviews start from it, and go on the same pull request.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use ruvi_harnessd::agent_accepted::AcceptedFile;
use ruvi_harnessd::chats::sent::SentCode;
use serde::Deserialize;
use serde_json::Value;

use crate::chat::Target;
use crate::review_heads::{Agent, agent_of, lock};
use crate::review_proofs::OpenedReview;
use crate::review_share::before_of;

/// Whether the code accepted in the review of this `review/resolved` went to
/// a pull request, and the user's files are as they were.
pub(crate) fn went_to_pull_request(params: &Value) -> bool {
    !params["pullRequest"].is_null()
}

/// `pullRequest` of `review/resolved`.
#[derive(Deserialize)]
struct PullRequest {
    branch: String,
    commit: String,
    ticket: String,
}

/// What this Ruvi knows of a chat's pull request.
#[derive(Default)]
struct Kept {
    code: Option<SentCode>,
    /// The daemon doesn't have it yet.
    unsaved: bool,
    /// How many reviews added to it.
    added: u64,
}

/// What the pull request of each chat has.
#[derive(Clone, Default)]
pub(crate) struct Sent(Arc<Mutex<HashMap<Agent, Kept>>>);

impl Sent {
    /// The code of `target`'s chat that is not in the user's files.
    pub(crate) fn of(&self, target: &Target) -> Option<SentCode> {
        lock(&self.0).get(&agent_of(target))?.code.clone()
    }

    /// How many reviews added to it, for [`Self::prepared`].
    pub(crate) fn added(&self, target: &Target) -> u64 {
        lock(&self.0)
            .get(&agent_of(target))
            .map_or(0, |kept| kept.added)
    }

    /// The daemon says what of it the user's files still lack: `told`, asked
    /// when `added` reviews had added to it. An answer that lacks the last
    /// one counts for nothing.
    pub(crate) fn prepared(&self, target: &Target, added: u64, told: Option<SentCode>) {
        let mut all = lock(&self.0);
        let kept = all.entry(agent_of(target)).or_default();
        if !kept.unsaved && kept.added == added {
            kept.code = told.filter(|told| !told.is_done());
        }
    }

    /// The daemon has `code` of `target`'s chat now.
    pub(crate) fn saved(&self, target: &Target, code: &SentCode) {
        if let Some(kept) = lock(&self.0).get_mut(&agent_of(target))
            && kept.code.as_ref() == Some(code)
        {
            kept.unsaved = false;
        }
    }

    /// Takes the `review/resolved` of `opened`, whose accepted code went to a
    /// pull request.
    pub(crate) fn resolved(&self, opened: &OpenedReview, params: &Value) {
        let pull = match PullRequest::deserialize(&params["pullRequest"]) {
            Ok(pull) => pull,
            Err(err) => {
                eprintln!("ruvi-harness: the next review can't use the pull request: {err}");
                return;
            }
        };
        let target = &opened.work.target;
        let mut all = lock(&self.0);
        let kept = all.entry(agent_of(target)).or_default();
        kept.unsaved = true;
        kept.added += 1;
        let sent = kept.code.get_or_insert_with(|| SentCode {
            branch: String::new(),
            commit: String::new(),
            ticket: String::new(),
            files: Vec::new(),
            solving: Vec::new(),
        });
        (sent.branch, sent.commit, sent.ticket) = (pull.branch, pull.commit, pull.ticket);
        for file in params["applied"].as_array().into_iter().flatten() {
            if file["acceptedHunks"].as_u64().is_none_or(|n| n == 0) {
                continue;
            }
            match accepted(&target.project_root, opened, file) {
                Some(file) => {
                    sent.solving.retain(|path| *path != file.path);
                    add(&mut sent.files, file);
                }
                None => eprintln!(
                    "ruvi-harness: not known in the pull request: {}",
                    file["path"]
                ),
            }
        }
    }
}

/// `file`, one of `applied` in `review/resolved`, before and after.
fn accepted(root: &Path, opened: &OpenedReview, file: &Value) -> Option<AcceptedFile> {
    let before = before_of(root, &opened.files.befores, file)?;
    let after = if file["deleted"] == true {
        None
    } else {
        Some(file["text"].as_str()?.to_owned())
    };
    Some(AcceptedFile {
        path: before.path.clone(),
        before: before.text.clone(),
        after,
    })
}

/// A file that the pull request had already keeps the user's text from before
/// the first review.
fn add(files: &mut Vec<AcceptedFile>, new: AcceptedFile) {
    match files.iter_mut().find(|file| file.path == new.path) {
        Some(file) => file.after = new.after,
        None => files.push(new),
    }
}

#[cfg(test)]
#[path = "review_sent_tests.rs"]
mod tests;
