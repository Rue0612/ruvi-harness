//! What happened to one task: its agent, the tries, and the agents that
//! gave up.

use serde::{Deserialize, Serialize};

use super::asks::Asks;
use super::talk::Mail;
use super::talk_answers::HelpReason;
use super::{AfterFailure, Code, TeamError};

/// Failures of one kind that close an agent.
pub(super) const MAX_SAME_FAILURES: usize = 3;
/// Agents a task gets before the user decides.
const MAX_AGENTS: usize = 2;

/// How a task's test failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// What went wrong. It never has the test's code.
    pub message: String,
    /// Where, as `path:line:column`.
    pub at: Option<String>,
}

impl Failure {
    /// Whether both went wrong in the same way. Lines move as the agent
    /// edits, so the place does not count.
    #[must_use]
    pub fn is_like(&self, other: &Self) -> bool {
        self.message == other.message
    }
}

/// Why an agent closed without finishing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Its test kept failing in the same way.
    SameFailure(Failure),
    /// It reached its limit of tokens or cost.
    Limit,
    /// Its process ended or could not go on.
    Ended,
    /// The user stopped it.
    Stopped,
    /// A safety check stopped it.
    Unsafe,
    /// It asked for help.
    AskedForHelp(HelpReason),
    /// It can't build on work the user accepted.
    RefusedWork {
        /// The task that did that work.
        task: String,
        /// The test that fails.
        test: String,
    },
}

/// An agent that closed without finishing. Its work stays for the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closed {
    /// Its id.
    pub agent: String,
    /// Why it closed.
    pub why: Why,
    /// The tokens it spent on the task.
    #[serde(default)]
    pub tokens: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    /// With no agent.
    Open,
    Working {
        agent: String,
        failures: Vec<Failure>,
    },
    /// Its test passes with its work alone, and it waits to be tested with
    /// the work of others.
    Joining {
        agent: String,
        failures: Vec<Failure>,
    },
    /// Its agent has to open again and hear `prompt`.
    Back {
        agent: String,
        failures: Vec<Failure>,
        prompt: String,
    },
    Review {
        agent: String,
    },
    Stuck,
    Done,
    /// The user wants the goal without it.
    LeftOut,
}

/// What happened to one task.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Work {
    pub(super) stage: Stage,
    /// Agents it may still get before the user decides.
    pub(super) agents_left: usize,
    pub(super) tokens: u64,
    /// Those of the agents before the last one.
    #[serde(default)]
    pub(super) counted: u64,
    /// How many times its test failed since the user last sent an agent to it.
    #[serde(default)]
    pub(super) failed: usize,
    closed: Vec<Closed>,
    /// The user paused it alone.
    #[serde(default)]
    pub(super) paused: bool,
    /// The agent whose work the user accepted.
    #[serde(default)]
    pub(super) done_by: Option<String>,
    /// The commits of its last agent.
    #[serde(default)]
    pub(super) code: Option<Code>,
    /// What other agents and the harness have for its agent.
    #[serde(default)]
    pub(super) mail: Mail,
    /// What its agent asked the user for.
    #[serde(default)]
    pub(super) asks: Asks,
    /// How many requests for access of its agents reached the user.
    #[serde(default)]
    pub(super) access_asked: usize,
}

impl Default for Work {
    fn default() -> Self {
        Self {
            stage: Stage::Open,
            agents_left: MAX_AGENTS,
            tokens: 0,
            counted: 0,
            failed: 0,
            closed: Vec::new(),
            paused: false,
            done_by: None,
            code: None,
            mail: Mail::default(),
            asks: Asks::default(),
            access_asked: 0,
        }
    }
}

impl Work {
    /// The agent that works on it.
    #[must_use]
    pub fn agent(&self) -> Option<&str> {
        match &self.stage {
            Stage::Working { agent, .. } => Some(agent),
            _ => None,
        }
    }

    /// The agent that has it, also while it is closed: it waits for others,
    /// for a place or for the user's review.
    #[must_use]
    pub fn its_agent(&self) -> Option<&str> {
        match &self.stage {
            Stage::Working { agent, .. }
            | Stage::Joining { agent, .. }
            | Stage::Back { agent, .. }
            | Stage::Review { agent } => Some(agent),
            Stage::Open | Stage::Stuck | Stage::Done | Stage::LeftOut => None,
        }
    }

    /// The commits of its last agent.
    #[must_use]
    pub const fn code(&self) -> Option<&Code> {
        self.code.as_ref()
    }

    /// The agent whose work waits for the user's review.
    #[must_use]
    pub fn in_review(&self) -> Option<&str> {
        match &self.stage {
            Stage::Review { agent } => Some(agent),
            _ => None,
        }
    }

    /// The agent whose work the user accepted.
    #[must_use]
    pub fn done_by(&self) -> Option<&str> {
        self.done_by.as_deref()
    }

    /// How many times its agent said it was done and the test failed.
    #[must_use]
    pub const fn tries(&self) -> usize {
        match &self.stage {
            Stage::Working { failures, .. }
            | Stage::Joining { failures, .. }
            | Stage::Back { failures, .. } => failures.len(),
            _ => 0,
        }
    }

    /// How many times its test failed, with all its agents, since the user
    /// last sent one to it.
    #[must_use]
    pub const fn failed(&self) -> usize {
        self.failed
    }

    /// The agents that gave up, the first one first.
    #[must_use]
    pub fn closed(&self) -> &[Closed] {
        &self.closed
    }

    /// The tokens of all its agents.
    #[must_use]
    pub const fn tokens(&self) -> u64 {
        self.tokens
    }

    pub(super) const fn is_done(&self) -> bool {
        matches!(self.stage, Stage::Done)
    }

    pub(super) const fn is_left_out(&self) -> bool {
        matches!(self.stage, Stage::LeftOut)
    }

    /// Whether nothing is left to do.
    pub(super) const fn is_settled(&self) -> bool {
        self.is_done() || self.is_left_out()
    }

    /// Nobody does it any more. Returns its agent when that is open.
    pub(super) fn leave_out(&mut self) -> Option<String> {
        let open = self.agent().map(str::to_owned);
        self.asks.clear();
        self.stage = Stage::LeftOut;
        open
    }

    pub(super) fn give(&mut self, agent: &str) {
        self.paused = false;
        self.stage = Stage::Working {
            agent: agent.to_owned(),
            failures: Vec::new(),
        };
    }

    /// The failures of `agent`, which must have the task.
    pub(super) fn failures_of(&mut self, agent: &str) -> Result<&mut Vec<Failure>, TeamError> {
        match &mut self.stage {
            Stage::Working {
                agent: its,
                failures,
            } if its == agent => Ok(failures),
            _ => Err(TeamError::NotItsAgent),
        }
    }

    pub(super) fn close(&mut self, agent: &str, why: Why) -> Result<AfterFailure, TeamError> {
        self.failures_of(agent)?;
        self.asks.clear();
        // The user stopped it, or has to look at what it did or got, so nobody
        // takes over by itself.
        let decided = matches!(why, Why::Stopped | Why::Unsafe | Why::RefusedWork { .. });
        self.closed.push(Closed {
            agent: agent.to_owned(),
            why,
            tokens: Some(self.tokens.saturating_sub(self.counted)),
        });
        self.counted = self.tokens;
        self.agents_left = self.agents_left.saturating_sub(1);
        if decided || self.agents_left == 0 {
            self.stage = Stage::Stuck;
            return Ok(AfterFailure::Stuck);
        }
        self.stage = Stage::Open;
        Ok(AfterFailure::NewAgent)
    }
}
