//! The `propose_team` tool: an agent proposes a plan for a team, and the
//! harness checks it (`docs/collective-design.md` §3, decision `0031`).
//!
//! The plan is untrusted text. The answer to the agent has only the plan's
//! names, which the check keeps to plain ASCII. When one agent is enough the
//! user chooses, on a card made of numbers the harness counted and the goal.
//! A plan for a team becomes a draft on the user's map (decision `0038`).
//! Nothing starts from here, so Plan turns have the tool too.

use std::fmt;
use std::sync::Arc;

use collective::plan::{MAX_PLAN_BYTES, Plan, TeamSize};
use ruvi_harness_sandbox::ExecutionMode;
use serde_json::{Value, json};

use crate::agent_confirm::SUMMARY_LIMIT;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_turn_asks::TurnAsks;
use crate::backend::permission::cut_chars;
use crate::hidden_chars::{show_hidden, show_hidden_lines};

/// Tool name: propose a plan for a team.
pub const TOOL_PROPOSE_TEAM: &str = "propose_team";
/// The daemon's ask to the client when one agent is enough for a plan.
pub const AGENT_TEAM: &str = "agent/team";
/// The answer's field with the choice, one of [`TeamChoice`].
pub const CHOICE: &str = "choice";
/// How the format is explained, before an example.
const FORMAT: &str = "A plan is TOML, as in the example. Rules:
- Split the work so that tasks run at the same time. Each task gets a fresh agent.
- `owns`: whole files (`src/a.rs`) or symbols (`src/a.rs::Store::save`), existing or new. Two tasks may own the same code only when one comes after the other in `after`.
- `contract`: a function or type that one task provides and others need. Its signature has names and types only. Needing one does not make a task wait.
- `after`: ids of tasks that must be done first. Use it only when a contract is not enough.
- `size`: small, medium or large.
- `test`: a new test file that judges the task, in `tests/` or ending in `tests.rs`, with its whole code. The task's agent does not see it.
Call propose_team again with the whole text in `plan`.

";
/// The user chose one agent, in a turn that may write.
const ALONE: &str = "The user chose one agent: you. No team starts. Do the work of the plan now.";
/// The user chose one agent, in a turn that only reads.
const ALONE_LATER: &str = "The user chose one agent: you. No team starts. This turn only reads, so \
     end it with one short line; the next message starts the work.";
/// The user chose one agent, in the project's chat, which does no work.
pub(crate) const OPEN_ONE: &str = "The user chose one agent. No team starts. Open it now with \
     `open_agent`, for all of the plan.";
/// Nobody chose.
const NO_ANSWER: &str = "One agent is enough for this plan, and the user did not choose. Nothing \
     starts. End your turn.";
/// How the answer to a plan that waits for the user goes on, after its id.
const WAITS: &str = "is a draft on the user's map. Nothing starts until they say yes there. Tell \
     them in one line, and end your turn. If they ask for changes, call propose_team with only this \
     id in `draft` to read the text again, since they can edit it, and then with the whole new \
     text in `plan` too.";

/// How the answer to another text of a stuck task goes on, after the task.
const FIX_WAITS: &str = "has another text now, which waits for the user. Nothing starts until they \
     say yes. Tell them in a sentence what was wrong and what the new text changes, and end your \
     turn.";

/// What waits for the user now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// A plan, by the id of its draft.
    Draft(String),
    /// Another text of a task that is stuck, by the task's id.
    Fix(String),
}

/// What the user is asked when one agent is enough.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamQuestion {
    /// The plan's goal, with its hidden characters made visible.
    pub goal: String,
    /// How many tasks the plan has.
    pub tasks: usize,
    /// Most tasks that run at the same time.
    pub at_once: usize,
    /// How fast a team goes at best, next to one agent, in percent.
    pub speedup_percent: u32,
}

/// What the user chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeamChoice {
    /// One agent does it all.
    OneAgent,
    /// A team, even so.
    Team,
}

impl TeamChoice {
    /// Both, the cheaper one first.
    pub const ALL: [Self; 2] = [Self::OneAgent, Self::Team];

    /// Its name in the answer to [`AGENT_TEAM`].
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::OneAgent => "one_agent",
            Self::Team => "team",
        }
    }

    /// The choice in `answer`. Anything else is no choice.
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        let id = answer.get(CHOICE)?.as_str()?;
        Self::ALL.into_iter().find(|choice| choice.id() == id)
    }
}

/// Where the plans of one agent wait for the user.
pub trait PlanDrafts: Send + Sync + fmt::Debug {
    /// Keeps the plan `text`, which passed every check, the next text of the
    /// draft `replaces`, or another one for a stuck task of that plan.
    ///
    /// # Errors
    /// Why it can't wait, for the agent to read.
    fn keep(&self, text: &str, plan: &Plan, replaces: Option<&str>) -> Result<Waiting, String>;

    /// The text of the agent's plan `id` now.
    ///
    /// # Errors
    /// Why there is none, for the agent to read.
    fn text(&self, id: &str) -> Result<String, String>;
}

/// One agent's `propose_team` tool.
#[derive(Debug)]
pub struct TeamProposals {
    mode: Arc<TurnMode>,
    asks: Arc<TurnAsks>,
    drafts: Box<dyn PlanDrafts>,
    /// What the agent hears when the user chose one agent, in a turn that may
    /// write and in one that only reads.
    alone: [&'static str; 2],
}

impl TeamProposals {
    /// The tool that reads the turn's mode from `mode`, asks through `asks`
    /// and leaves plans in `drafts`.
    #[must_use]
    pub const fn new(
        mode: Arc<TurnMode>,
        asks: Arc<TurnAsks>,
        drafts: Box<dyn PlanDrafts>,
    ) -> Self {
        Self {
            mode,
            asks,
            drafts,
            alone: [ALONE, ALONE_LATER],
        }
    }

    /// The same for the project's chat: one agent for the plan is another
    /// agent.
    #[must_use]
    pub(crate) const fn of_project_chat(mut self) -> Self {
        self.alone = [OPEN_ONE; 2];
        self
    }

    /// Checks the plan in `arguments` (`{ "plan": "...", "draft"?: id }`) and
    /// leaves it for the user. Without a plan, it gives the text of the
    /// draft, or explains the format.
    ///
    /// # Errors
    /// What is wrong with the plan, one problem a line.
    pub fn propose(&self, arguments: &Value) -> Result<String, String> {
        let replaces = match arguments.get("draft") {
            None | Some(Value::Null) => None,
            Some(id) => Some(id.as_str().ok_or("`draft` must be a string")?),
        };
        let text = match (arguments.get("plan"), replaces) {
            (None | Some(Value::Null), Some(id)) => return self.drafts.text(id),
            (None | Some(Value::Null), None) => return Ok(format!("{FORMAT}{}", Plan::EXAMPLE)),
            (Some(plan), _) => plan.as_str().ok_or("`plan` must be a string")?,
        };
        let plan = Plan::from_toml(text).map_err(|err| show_hidden_lines(&err.to_string()))?;
        let problems = plan.check();
        if !problems.is_empty() {
            let lines: Vec<String> = problems.iter().map(|p| format!("- {p}")).collect();
            return Err(format!("The plan has problems:\n{}", lines.join("\n")));
        }
        let shape = plan.shape();
        let keep = || {
            Ok(match self.drafts.keep(text, &plan, replaces)? {
                Waiting::Draft(id) => format!("The plan `{id}` {WAITS}"),
                Waiting::Fix(task) => format!("The task `{task}` {FIX_WAITS}"),
            })
        };
        // The user already chose a team for a draft they want changed.
        if replaces.is_some() || shape.fits != TeamSize::OneAgent {
            return keep();
        }
        let question = TeamQuestion {
            goal: cut_chars(&show_hidden(&plan.goal), SUMMARY_LIMIT),
            tasks: plan.tasks.len(),
            at_once: shape.at_once,
            speedup_percent: shape.speedup_percent,
        };
        let answer = match (self.asks.choose(question), self.mode.get()) {
            (None, _) => NO_ANSWER,
            (Some(TeamChoice::Team), _) => return keep(),
            (Some(TeamChoice::OneAgent), ExecutionMode::Build) => self.alone[0],
            (Some(TeamChoice::OneAgent), ExecutionMode::Plan) => self.alone[1],
        };
        Ok(answer.to_owned())
    }
}

/// The tool's `tools/list` entry. The format is not here, since every chat
/// pays for this text.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_PROPOSE_TEAM,
        "description": "Propose a plan for a team of agents, only when the user asks for a team \
                        or the goal splits into parts that can be done at the same time. Call it \
                        with no plan first, to get the format. The harness checks the plan and \
                        asks the user; nothing starts without them.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "plan": { "type": "string", "maxLength": MAX_PLAN_BYTES },
                "draft": { "type": "string", "description": "Id of your draft that `plan` replaces, or alone to read it." }
            }
        }
    })
}

#[cfg(test)]
#[path = "agent_team_tests.rs"]
mod tests;
