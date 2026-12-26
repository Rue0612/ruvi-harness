//! The calls that the agent of a task may make only with the user's yes, and
//! what the user answered (decision `0049`). They wait as long as it takes:
//! no answer is never a no.

use serde::{Deserialize, Serialize};

use super::{Team, TeamError, Work};

/// Calls of one agent that may wait for the user at once.
pub const MAX_ASKS: usize = 5;

/// One call, as the user reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    /// The tool's name.
    pub tool: String,
    /// What the call is for, in one line. It says nothing the input doesn't.
    pub summary: String,
    /// The whole input.
    pub input: String,
}

impl Call {
    /// Whether both do the same. The summary changes nothing.
    fn does_as(&self, other: &Self) -> bool {
        self.tool == other.tool && self.input == other.input
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answer {
    /// The user did not answer.
    Open,
    /// The agent may make the call once, and does not know yet.
    Allowed,
    /// The agent knows. What it does not use in that turn is over.
    Told,
}

/// A call and its answer. A no is only a letter.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Ask {
    call: Call,
    answer: Answer,
}

/// Whether an agent may make a call now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// Yes, this once.
    Allowed,
    /// The user has to answer first.
    Waits,
    /// No, and the user is not asked: too many calls wait already.
    TooMany,
}

impl Work {
    /// The calls of its agent that wait for the user, the first one first.
    pub fn asks(&self) -> impl Iterator<Item = &Call> {
        let open = self.asks.iter().filter(|ask| ask.answer == Answer::Open);
        open.map(|ask| &ask.call)
    }
}

impl Team {
    /// `agent` wants to make `call`. Uses up the user's yes to it, if there
    /// is one, and otherwise keeps it for the user.
    ///
    /// # Errors
    ///
    /// When the agent has no task.
    pub fn ask_user(&mut self, agent: &str, call: Call) -> Result<Asked, TeamError> {
        let task = self.task_of(agent).ok_or(TeamError::NotItsAgent)?;
        let task = task.to_owned();
        let work = self.work_mut(&task)?;
        if let Some(at) = work.asks.iter().position(|ask| ask.call.does_as(&call)) {
            if work.asks[at].answer == Answer::Open {
                return Ok(Asked::Waits);
            }
            work.asks.remove(at);
            return Ok(Asked::Allowed);
        }
        if work.asks().count() >= MAX_ASKS {
            return Ok(Asked::TooMany);
        }
        work.asks.push(Ask {
            call,
            answer: Answer::Open,
        });
        Ok(Asked::Waits)
    }

    /// The user answers `call` of the agent of `task`, which hears it when it
    /// goes on. A yes is for this call only, once.
    ///
    /// # Errors
    ///
    /// When no such call waits.
    pub fn answer_ask(&mut self, task: &str, call: &Call, allow: bool) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        let is_it = |ask: &Ask| ask.answer == Answer::Open && ask.call == *call;
        let at = work.asks.iter().position(is_it);
        let at = at.ok_or(TeamError::NotAsked)?;
        if allow {
            work.asks[at].answer = Answer::Allowed;
        } else {
            work.asks.remove(at);
        }
        work.mail.letters.push(told(call, allow));
        Ok(())
    }

    /// Whether the agent of `task` has nothing to do before the user answers.
    #[must_use]
    pub fn waits_for_user(&self, task: &str) -> bool {
        let work = self.work.get(task);
        work.is_some_and(|work| work.mail.letters.is_empty() && work.asks().next().is_some())
    }

    /// `agent` starts a turn: a yes that it knew of and did not use is over.
    pub fn starts_turn(&mut self, agent: &str) {
        if let Some(task) = self.task_of(agent).map(str::to_owned)
            && let Some(work) = self.work.get_mut(&task)
        {
            work.asks.retain(|ask| ask.answer != Answer::Told);
        }
    }

    /// The agent of `task` read its letters, so it knows every answer.
    pub(super) fn knows_answers(&mut self, task: &str) {
        let asks = self.work.get_mut(task).map(|work| &mut work.asks);
        for ask in asks.into_iter().flatten() {
            if ask.answer == Answer::Allowed {
                ask.answer = Answer::Told;
            }
        }
    }
}

/// What the agent hears about `call`.
fn told(call: &Call, allow: bool) -> String {
    let Call { tool, input, .. } = call;
    if allow {
        format!(
            "The user allowed this call, once. Make it again now, exactly the same:\n\
             {tool} {input}"
        )
    } else {
        format!("The user did not allow this call. Do your task without it:\n{tool} {input}")
    }
}
