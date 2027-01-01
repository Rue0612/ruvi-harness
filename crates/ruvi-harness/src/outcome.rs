//! How a turn's review ended, back in its chat (Ruvi ADR 0031).
//!
//! A review waits for the user in the chat whose turn opened it. Ruvi sends
//! `review/resolved` once the user finishes or cancels it, and the chat then
//! shows what the user kept, one line per file. The reasons for the rejected
//! hunks go to the agent with the user's next message: a rejection never
//! starts a turn by itself. They wait in the chat until a turn that carried
//! them succeeds.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use serde_json::Value;

use crate::chat::Target;
use crate::chat_feed::{Feed, Opens};
use crate::chat_output::{ChatOut, clean};
use ruvi_plugin_sdk::protocol::{ChatBlockKind, ReviewPullRequestParams};

/// Opens the rejection reasons sent ahead of the user's next message.
const FEEDBACK_HEADER: &str = "In the review of your last change, the user rejected these parts:";
/// Ends the block of a review whose reasons were not sent yet.
const REASONS_WAIT: &str = "Your reasons go to the agent with your next message";
/// Ends it instead in a saved chat, when the Ruvi that had them is gone.
const REASONS_LOST: &str = "Your reasons were not sent";

/// The `decision` of a review whose hunks were all accepted.
const ACCEPTED: &str = "accepted";

/// What the user owes an agent whose reasons were not sent yet.
const SEND_REASONS: &str = "send your reasons";

/// `review/resolved` parameters, as in Ruvi's `:help plugin-api`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resolved {
    review: u64,
    decision: String,
    #[serde(default)]
    applied: Vec<Applied>,
    /// Where the accepted code went, when it is not in the user's files.
    #[serde(default)]
    pull_request: Option<PullRequest>,
}

#[derive(Debug, Deserialize)]
struct PullRequest {
    repository: String,
    branch: String,
    /// The user sent it without reading it in Ruvi.
    #[serde(default)]
    unread: bool,
}

/// One file's outcome in `review/resolved`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Applied {
    #[serde(default)]
    path: Option<String>,
    /// Whether it went to the trash.
    #[serde(default)]
    deleted: bool,
    accepted_hunks: usize,
    rejected_hunks: usize,
    #[serde(default)]
    rejection_reasons: Vec<Reason>,
}

/// Why the user rejected one hunk.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reason {
    base_line: usize,
    reason: String,
}

/// An agent: its project and id.
pub type Agent = (PathBuf, String);

/// A block that waits in a chat.
struct Shown {
    agent: Agent,
    feed: Feed,
    block: u64,
    text: String,
    /// Who explained the review and for how much, below the text.
    explained: Option<String>,
    /// What comes of a pull request that the user asked for, below that.
    direct: Option<String>,
}

impl Shown {
    fn new(agent: Agent, feed: &Feed, kind: ChatBlockKind, text: String, opens: Opens) -> Self {
        Self {
            block: feed.wait(kind, &text, Some(opens)),
            feed: feed.clone(),
            agent,
            text,
            explained: None,
            direct: None,
        }
    }

    /// All that the block says.
    fn full(&self) -> String {
        let lines = [
            Some(&self.text),
            self.explained.as_ref(),
            self.direct.as_ref(),
        ];
        let lines = lines.into_iter().flatten().map(String::as_str);
        lines.collect::<Vec<_>>().join("\n")
    }

    /// Shows the block in `feed` instead, once: a saved chat has it already.
    fn move_to(&mut self, feed: &Feed, kind: ChatBlockKind, opens: Opens) {
        self.feed.settle(self.block);
        let origin = self.feed.origin(self.block);
        let there = origin.and_then(|origin| feed.wait_again(&origin, opens.clone()));
        self.block = there.unwrap_or_else(|| feed.wait(kind, &self.full(), Some(opens)));
        self.feed = feed.clone();
    }
}

/// The reasons one review ended with.
struct Reasons {
    shown: Shown,
    text: String,
}

/// A review whose code went to GitHub, where its pull request isn't open yet.
struct Going {
    agent: Agent,
    feed: Feed,
    repository: String,
    branch: String,
}

/// All by review.
#[derive(Default)]
struct State {
    going: BTreeMap<u64, Going>,
    open: BTreeMap<u64, Shown>,
    unsent: BTreeMap<u64, Reasons>,
}

/// The reasons that go ahead of one message.
#[derive(Debug, PartialEq, Eq)]
pub struct Feedback {
    /// What the agent reads.
    pub text: String,
    /// The reviews the reasons are from.
    reviews: Vec<u64>,
}

/// The reviews that wait for the user, and the reasons that wait for each
/// agent.
#[derive(Clone, Default)]
pub struct Outcomes(Arc<Mutex<State>>);

impl Outcomes {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the state usable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows review `review`, opened by `target`'s turn, in `feed`, where it
    /// waits until it ends.
    pub fn opened(&self, review: u64, target: &Target, feed: &Feed, text: String) {
        let (agent, opens) = (agent_key(target), Opens::Review(review));
        // Locked first: `needs` runs as soon as the feed tells the news.
        let mut state = self.lock();
        let shown = Shown::new(agent, feed, ChatBlockKind::Review, text, opens);
        state.open.insert(review, shown);
    }

    /// Review `review` changed while it waits: its block says `text`.
    pub fn updated(&self, review: u64, text: String) {
        if let Some(shown) = self.lock().open.get_mut(&review) {
            shown.text = text;
            shown.feed.update(shown.block, &shown.full());
        }
    }

    /// Says `line` below the block of review `review` while it waits, or
    /// nothing.
    pub fn explained(&self, review: u64, line: Option<String>) {
        if let Some(shown) = self.lock().open.get_mut(&review) {
            shown.explained = line;
            shown.feed.update(shown.block, &shown.full());
        }
    }

    /// Says `line` last in the block of review `review` while it waits: what
    /// comes of the pull request that the user asked for.
    pub fn direct(&self, review: u64, line: String) {
        if let Some(shown) = self.lock().open.get_mut(&review) {
            shown.direct = Some(line);
            shown.feed.update(shown.block, &shown.full());
        }
    }

    /// All that the block of review `review` says while it waits.
    #[cfg(test)]
    pub(crate) fn said(&self, review: u64) -> String {
        self.lock().open[&review].full()
    }

    /// Shows review `review` of work from before on `block`, the line the
    /// earlier chat had for it, or else on a new one.
    pub fn opened_again(&self, review: u64, target: &Target, feed: &Feed, text: String) {
        let opens = Opens::Review(review);
        let line = feed.unfinished_review();
        let line = line.and_then(|block| feed.wait_again(&feed.origin(block)?, opens));
        let Some(block) = line else {
            return self.opened(review, target, feed, text);
        };
        feed.update(block, &text);
        let shown = Shown {
            agent: agent_key(target),
            feed: feed.clone(),
            block,
            text,
            explained: None,
            direct: None,
        };
        self.lock().open.insert(review, shown);
    }

    /// What each agent needs from the user, a review last.
    pub fn needs(&self) -> Vec<(Agent, String)> {
        let state = self.lock();
        let reasons = state.unsent.values();
        let reasons = reasons.map(|r| (r.shown.agent.clone(), SEND_REASONS.to_owned()));
        let reviews = state.open.iter();
        let reviews = reviews.map(|(id, shown)| (shown.agent.clone(), format!("review {id}")));
        reasons.chain(reviews).collect()
    }

    /// The agents with an open review.
    pub fn in_review(&self) -> Vec<Agent> {
        let state = self.lock();
        let open = state.open.values();
        open.map(|shown| shown.agent.clone()).collect()
    }

    /// Takes a `review/resolved`: shows how the review ended in its chat and
    /// keeps the rejection reasons for the agent. Other reviews are ignored.
    /// Returns the agent when the user accepted all of it.
    pub fn resolved(&self, params: Value) -> Option<Agent> {
        let resolved = serde_json::from_value::<Resolved>(params).ok()?;
        let mut state = self.lock();
        let Shown {
            agent, feed, block, ..
        } = state.open.remove(&resolved.review)?;
        feed.settle(block);
        let (summary, reasons) = (
            summary(&resolved, &agent.0),
            reasons_text(&resolved, &agent.0),
        );
        if let Some(pull) = resolved.pull_request {
            let going = Going {
                agent: agent.clone(),
                feed: feed.clone(),
                repository: pull.repository,
                branch: pull.branch,
            };
            state.going.insert(resolved.review, going);
        }
        let kind = ChatBlockKind::ReviewEnded;
        if reasons.is_empty() {
            feed.show(ChatOut::Block(kind, summary));
            return (resolved.decision == ACCEPTED).then_some(agent);
        }
        let summary = format!("{summary}\n{REASONS_WAIT}");
        let reasons = Reasons {
            shown: Shown::new(agent, &feed, kind, summary, Opens::Reasons),
            text: reasons,
        };
        state.unsent.insert(resolved.review, reasons);
        None
    }

    /// Takes a `review/pull-request`: says in the chat of that review which
    /// pull request its code is in, once.
    pub fn pull_opened(&self, params: &Value) {
        let Ok(opened) = ReviewPullRequestParams::deserialize(params) else {
            return;
        };
        let mut state = self.lock();
        let Entry::Occupied(going) = state.going.entry(opened.review.0) else {
            return;
        };
        let here = going.get();
        if (&here.repository, &here.branch) != (&opened.repository, &opened.branch) {
            return;
        }
        let text = format!("Pull request #{}: {}", opened.number, clean(&opened.url));
        let said = ChatOut::Block(ChatBlockKind::ReviewEnded, text);
        going.remove().feed.show(said);
    }

    /// Shows in `feed`, a chat just opened with `target`, what still waits
    /// from its earlier chats.
    pub fn reopened(&self, target: &Target, feed: &Feed) {
        let (agent, mut state) = (agent_key(target), self.lock());
        for (review, shown) in &mut state.open {
            if shown.agent == agent {
                shown.move_to(feed, ChatBlockKind::Review, Opens::Review(*review));
            }
        }
        for Reasons { shown, .. } in state.unsent.values_mut() {
            if shown.agent == agent {
                shown.move_to(feed, ChatBlockKind::ReviewEnded, Opens::Reasons);
            }
        }
        for going in state.going.values_mut() {
            if going.agent == agent {
                going.feed = feed.clone();
            }
        }
        for (block, text) in feed.settled_with(REASONS_WAIT) {
            feed.update(block, &text.replace(REASONS_WAIT, REASONS_LOST));
        }
    }

    /// The reasons to send ahead of the user's next message to `target`, if
    /// any. They stay until [`Self::delivered`].
    pub fn feedback(&self, target: &Target) -> Option<Feedback> {
        let (agent, state) = (agent_key(target), self.lock());
        let mine = || state.unsent.iter().filter(|(_, r)| r.shown.agent == agent);
        let reviews: Vec<u64> = mine().map(|(review, _)| *review).collect();
        let reasons: String = mine().map(|(_, r)| r.text.as_str()).collect();
        (!reviews.is_empty()).then(|| Feedback {
            text: format!("{FEEDBACK_HEADER}\n{reasons}\n"),
            reviews,
        })
    }

    /// The turn that carried `feedback` succeeded: its reasons are sent.
    /// Reasons given since then stay.
    pub fn delivered(&self, feedback: &Feedback) {
        let mut state = self.lock();
        for review in &feedback.reviews {
            if let Some(Reasons { shown, .. }) = state.unsent.remove(review) {
                shown.feed.settle(shown.block);
                let text = shown.text.replace(REASONS_WAIT, "Your reasons were sent");
                shown.feed.update(shown.block, &text);
            }
        }
    }
}

fn agent_key(target: &Target) -> Agent {
    (target.project_root.clone(), target.id.clone())
}

/// `path` on one line, relative to `root` when inside it. The agent may have
/// picked the name.
fn shown_path(path: Option<&str>, root: &Path) -> String {
    let Some(path) = path else {
        return "a file".to_owned();
    };
    let short = Path::new(path)
        .strip_prefix(root)
        .map_or_else(|_| path.to_owned(), |p| p.display().to_string());
    clean(&short).replace('\n', " ")
}

/// What the chat says of a file the user let go.
const DELETED: &str = "deleted (it is in the trash)";
/// The same when only the pull request has that.
const DELETED_THERE: &str = "deleted";

/// How such a review ended, when nobody read it.
const SENT_UNREAD: &str = "sent unread";
/// Said of its code.
const UNREAD: &str = " You did not read it here: read it on GitHub before you merge it.";

/// What the user kept of the review, one line per file.
fn summary(resolved: &Resolved, root: &Path) -> String {
    let files = &resolved.applied;
    if files
        .iter()
        .all(|file| !file.deleted && file.accepted_hunks + file.rejected_hunks == 0)
    {
        return format!("Review {} closed, nothing applied", resolved.review);
    }
    let unread = resolved.pull_request.as_ref().is_some_and(|p| p.unread);
    let ended = if unread {
        SENT_UNREAD
    } else {
        &resolved.decision
    };
    let mut text = format!("Review {} ended: {ended}", resolved.review);
    for file in &resolved.applied {
        let path = shown_path(file.path.as_deref(), root);
        if file.deleted {
            let deleted = match resolved.pull_request {
                Some(_) => DELETED_THERE,
                None => DELETED,
            };
            let _ = write!(text, "\n{path}: {deleted}");
            continue;
        }
        if unread {
            let _ = write!(text, "\n{path}");
            continue;
        }
        let _ = write!(
            text,
            "\n{path}: {} accepted, {} rejected",
            file.accepted_hunks, file.rejected_hunks,
        );
        for reason in &file.rejection_reasons {
            let _ = write!(text, "\n  line {}: {}", reason.base_line, reason.reason);
        }
    }
    if let Some(pull) = &resolved.pull_request {
        let (branch, repository) = (&pull.branch, &pull.repository);
        let (code, read) = if unread {
            ("code", UNREAD)
        } else {
            ("accepted code", "")
        };
        let _ = write!(
            text,
            "\nThe {code} is in the branch {branch} of {repository}, for a pull request. \
             Your files did not change.{read}"
        );
    }
    text
}

/// The rejection reasons, one `- path, line N: reason` each.
fn reasons_text(resolved: &Resolved, root: &Path) -> String {
    let mut text = String::new();
    for file in &resolved.applied {
        let path = shown_path(file.path.as_deref(), root);
        for reason in &file.rejection_reasons {
            let _ = writeln!(
                text,
                "- {path}, line {}: {}",
                reason.base_line, reason.reason
            );
        }
    }
    text
}

#[cfg(test)]
#[path = "outcome_tests.rs"]
mod tests;
