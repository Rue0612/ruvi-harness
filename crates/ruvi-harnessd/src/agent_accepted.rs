//! Code the user accepted from one agent, on its way to another that runs
//! (`docs/collective-design.md` §8, decision 0041).
//!
//! It waits here, in memory, until the agent is between two steps: before a
//! turn, or before one of the harness's tools runs. The agent hears about it
//! with that tool's answer or the turn's prompt.

use std::fmt::Debug;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, TryLockError};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_mcp_service::{AgentToolService, McpCaller, TOOLS_CALL};

/// How often one turn tries again to deliver what failed.
const MAX_TRIES: usize = 3;

/// One file as the user had it before they accepted a change, and after.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct AcceptedFile {
    /// Path from the root of the repository.
    pub path: String,
    /// The text before; `None` when there was no file.
    pub before: Option<String>,
    /// The text after; `None` when there is no file any more.
    pub after: Option<String>,
}

/// What came of one delivery.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Delivered {
    /// What the agent has to know, whole lines.
    pub news: String,
    /// How many of the files are dealt with.
    pub done: usize,
    /// Why the others have to be tried again.
    pub problem: Option<String>,
}

/// Puts accepted code into one agent's files.
pub trait Deliver: Send + Sync + Debug {
    /// Joins `files`, oldest change first, into the agent's files. A second
    /// call with the same files changes nothing more.
    fn deliver(&self, files: &[AcceptedFile]) -> Delivered;
}

#[derive(Debug, Default)]
struct State {
    waiting: Vec<AcceptedFile>,
    tries: usize,
    news: String,
}

/// The accepted code that waits for one agent.
#[derive(Debug)]
pub struct AcceptedCode {
    state: Mutex<State>,
    deliver: Box<dyn Deliver>,
    /// Held for reading while a tool runs, so no file changes under it.
    steps: RwLock<()>,
}

impl AcceptedCode {
    /// Nothing waits yet; `deliver` puts it into the agent's files.
    #[must_use]
    pub fn new(deliver: Box<dyn Deliver>) -> Self {
        Self {
            state: Mutex::default(),
            deliver,
            steps: RwLock::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `files` were accepted and wait for the agent's next step.
    pub fn add(&self, files: &[AcceptedFile]) {
        let mut state = self.lock();
        for file in files {
            queue(&mut state.waiting, file.clone());
        }
    }

    /// A turn is about to start: delivers what waits, and answers what the
    /// agent has to know first.
    pub fn before_turn(&self) -> Option<String> {
        self.lock().tries = 0;
        self.deliver_waiting();
        self.take_news()
    }

    /// Delivers `files` at once, before what waits. For code that no accept
    /// brought, so the caller tells the agent. Waits for a tool that runs.
    pub fn deliver_now(&self, files: &[AcceptedFile]) -> Delivered {
        let _alone = self.steps.write().unwrap_or_else(PoisonError::into_inner);
        self.deliver.deliver(files)
    }

    /// Delivers what waits, unless a tool runs now: the next step does then.
    fn deliver_waiting(&self) {
        let _alone = match self.steps.try_write() {
            Ok(alone) => alone,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let mut files = {
            let mut state = self.lock();
            if state.waiting.is_empty() || state.tries >= MAX_TRIES {
                return;
            }
            state.tries += 1;
            std::mem::take(&mut state.waiting)
        };
        let delivered = self.deliver.deliver(&files);
        let mut state = self.lock();
        state.news.push_str(&delivered.news);
        let Some(why) = delivered.problem else {
            state.tries = 0;
            return;
        };
        eprintln!("ruvi-harnessd: accepted code did not reach an agent: {why}");
        files.drain(..delivered.done.min(files.len()));
        // What was accepted meanwhile comes after.
        let newer = std::mem::replace(&mut state.waiting, files);
        for file in newer {
            queue(&mut state.waiting, file);
        }
    }

    fn take_news(&self) -> Option<String> {
        let news = std::mem::take(&mut self.lock().news);
        (!news.is_empty()).then_some(news)
    }
}

/// Adds `file` to `waiting`, as one change with the one before it when it
/// starts where that ended.
fn queue(waiting: &mut Vec<AcceptedFile>, file: AcceptedFile) {
    let last = waiting.iter().rposition(|w| w.path == file.path);
    match last {
        Some(at) if waiting[at].after == file.before => {
            waiting[at].after = file.after;
            if waiting[at].before == waiting[at].after {
                waiting.remove(at);
            }
        }
        _ => waiting.push(file),
    }
}

/// An agent's tools, which deliver accepted code between two calls.
pub struct WithAcceptedCode {
    tools: Arc<dyn AgentToolService>,
    accepted: Arc<AcceptedCode>,
}

impl WithAcceptedCode {
    /// `tools`, with `accepted` delivered before a call.
    #[must_use]
    pub fn new(tools: Arc<dyn AgentToolService>, accepted: Arc<AcceptedCode>) -> Self {
        Self { tools, accepted }
    }
}

impl AgentToolService for WithAcceptedCode {
    fn handle(&self, caller: &McpCaller, message: &Value) -> Option<Value> {
        if message["method"] != TOOLS_CALL {
            return self.tools.handle(caller, message);
        }
        self.accepted.deliver_waiting();
        let _running = self
            .accepted
            .steps
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let mut answer = self.tools.handle(caller, message)?;
        // A refused call has no content: the news waits for the next one.
        if let Some(content) = answer
            .pointer_mut("/result/content")
            .and_then(Value::as_array_mut)
            && let Some(news) = self.accepted.take_news()
        {
            content.push(json!({ "type": "text", "text": news }));
        }
        Some(answer)
    }
}

#[cfg(test)]
#[path = "agent_accepted_tests.rs"]
mod tests;
