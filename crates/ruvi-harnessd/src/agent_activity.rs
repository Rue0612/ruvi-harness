//! What each running agent does now, for the map of agents (harness decision
//! `0023`): the user's first message to it, its state and its last action.
//!
//! It lives in memory and ends with the agent; only the first message stays,
//! as the title of the saved chat (decision `0024`). The words are the
//! user's and the agent's, so they are data: one line, cut, with hidden
//! characters made visible.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;

use crate::agent_confirm::SUMMARY_LIMIT;
use crate::agent_output::tool_line;
use crate::agent_reason::Said;
use crate::backend::AgentEvent;
use crate::backend::permission::{PermissionRequest, cut_chars};
use crate::hidden_chars::show_hidden;
use crate::turn_waits::TurnWaits;

/// Longest first message kept, in characters.
const TASK_LIMIT: usize = 200;
/// Most characters read of a message to make its line.
const TASK_READ: usize = 4 * TASK_LIMIT;
/// The action while the agent answers in text.
const WRITING: &str = "writing a reply";

/// Whether the agent works or waits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    /// No turn runs.
    #[default]
    Idle,
    /// A turn runs.
    Working,
    /// A turn runs and asks the user whether a tool may run.
    Waiting,
}

/// What `agent/list` adds to each agent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Doing {
    /// Whether it works or waits.
    pub state: AgentState,
    /// The first message, once there is one.
    pub task: Option<String>,
    /// The last action of the turn that runs, or the call it asks about.
    pub now: Option<String>,
}

/// Counts what changes in the running agents, so a client can wait for the
/// next change instead of asking again and again.
#[derive(Debug, Default)]
pub struct Changes {
    count: Mutex<u64>,
    changed: Condvar,
}

impl Changes {
    fn lock(&self) -> MutexGuard<'_, u64> {
        self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Something changed.
    pub fn tell(&self) {
        *self.lock() += 1;
        self.changed.notify_all();
    }

    /// The count so far.
    #[must_use]
    pub fn count(&self) -> u64 {
        *self.lock()
    }

    /// Waits until the count is not `seen`, for up to `longest`.
    pub fn wait(&self, seen: u64, longest: Duration) {
        let waited = self
            .changed
            .wait_timeout_while(self.lock(), longest, |count| *count == seen);
        drop(waited);
    }
}

/// What one agent does.
#[derive(Debug, Default)]
pub struct Activity {
    doing: Mutex<Doing>,
    said: Mutex<Said>,
    changes: Arc<Changes>,
    waits: Arc<TurnWaits>,
}

/// Puts the agent back in a state when a turn or a question ends, however
/// it ends.
#[must_use]
pub struct Until<'a> {
    activity: &'a Activity,
    state: AgentState,
    now: Option<String>,
}

impl Drop for Until<'_> {
    fn drop(&mut self) {
        let now = self.now.take();
        self.activity.change(|doing| {
            doing.state = self.state;
            doing.now = now;
        });
    }
}

impl Activity {
    /// The activity of an agent that just started, told to `changes`. One
    /// that goes on with a chat has its `task` already.
    #[must_use]
    pub fn new(changes: Arc<Changes>, task: Option<String>, waits: Arc<TurnWaits>) -> Self {
        let doing = Doing {
            task,
            ..Doing::default()
        };
        Self {
            doing: Mutex::new(doing),
            said: Mutex::default(),
            changes,
            waits,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Doing> {
        self.doing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the agent does now: a command that waits for its turn, and
    /// otherwise its last action.
    #[must_use]
    pub fn doing(&self) -> Doing {
        let mut doing = self.lock().clone();
        if doing.state == AgentState::Working
            && let Some(waits) = self.waits.now()
        {
            doing.now = Some(waits);
        }
        doing
    }

    fn change(&self, change: impl FnOnce(&mut Doing)) {
        let mut doing = self.lock();
        let before = doing.clone();
        change(&mut doing);
        let changed = *doing != before;
        drop(doing);
        if changed {
            self.changes.tell();
        }
    }

    fn said(&self) -> MutexGuard<'_, Said> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Why the agent makes the call in `request`, as it wrote right before
    /// it. Empty when it gave no reason. Each reason is told once.
    #[must_use]
    pub fn reason_of(&self, request: &PermissionRequest) -> String {
        self.said().reason_of(request)
    }

    /// The same for its call to `tool`, one of the harness.
    #[must_use]
    pub fn reason_of_tool(&self, tool: &str) -> String {
        self.said().reason_of_tool(tool)
    }

    /// Its task is `task`, whatever its first message says.
    pub fn name(&self, task: &str) {
        self.change(|doing| doing.task = Some(one_line(task, TASK_LIMIT)));
    }

    /// A turn starts with `message`. The agent is idle again once the
    /// returned guard is dropped.
    pub fn turn(&self, message: &str) -> Until<'_> {
        *self.said() = Said::default();
        self.change(|doing| {
            doing.state = AgentState::Working;
            doing.now = None;
            if doing.task.is_none() {
                let task = one_line(message, TASK_LIMIT);
                doing.task = (!task.is_empty()).then_some(task);
            }
        });
        Until {
            activity: self,
            state: AgentState::Idle,
            now: None,
        }
    }

    /// The user is asked about `request` until the returned guard is
    /// dropped.
    pub fn asking(&self, request: &PermissionRequest) -> Until<'_> {
        let asked = one_line(&tool_line(&request.tool, &request.summary), SUMMARY_LIMIT);
        let mut now = None;
        self.change(|doing| {
            doing.state = AgentState::Waiting;
            now = doing.now.replace(asked);
        });
        Until {
            activity: self,
            state: AgentState::Working,
            now,
        }
    }

    /// Keeps what `event` says the agent does.
    pub fn saw(&self, event: &AgentEvent) {
        self.said().saw(event);
        let now = match event {
            AgentEvent::TextDelta { text } if !text.trim().is_empty() => WRITING.to_owned(),
            AgentEvent::ToolCall { tool, summary } => {
                one_line(&tool_line(tool, summary), SUMMARY_LIMIT)
            }
            _ => return,
        };
        self.change(|doing| {
            if doing.state == AgentState::Working {
                doing.now = Some(now);
            }
        });
    }
}

/// `text` on one line of up to `limit` characters.
pub(crate) fn one_line(text: &str, limit: usize) -> String {
    let start: String = text.trim_start().chars().take(TASK_READ).collect();
    let words: Vec<&str> = start.split_whitespace().collect();
    cut_chars(&show_hidden(&words.join(" ")), limit)
}

#[cfg(test)]
#[path = "agent_activity_tests.rs"]
mod tests;
