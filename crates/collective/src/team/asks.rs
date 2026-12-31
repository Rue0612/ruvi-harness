//! The calls that the agent of a task may make only with the user's yes, and
//! what the user answered (decision `0049`). They wait as long as it takes:
//! no answer is never a no.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{TOOL_TEAM_FORM, Team, TeamError, Work};

/// The tool with which an agent asks for a command (decision `0102`).
pub const TOOL_REQUEST_ACCESS: &str = "request_access";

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
    /// What the agent wrote right before it, empty when it gave no reason
    /// (decision `0131`). It changes nothing of what the call does.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

impl Call {
    /// The same call, for `reason`.
    #[must_use]
    pub fn because(self, reason: String) -> Self {
        Self { reason, ..self }
    }

    /// Asks for the names in `new`, which `signature` adds to `contract`
    /// (decision `0051`). `form` is the one the agent sent, and `now` the
    /// signature the contract has.
    #[must_use]
    pub fn new_name(
        form: &str,
        contract: &str,
        signature: &str,
        new: &[String],
        now: &str,
    ) -> Self {
        let names: Vec<String> = new.iter().map(|name| format!("`{name}`")).collect();
        let plural = if new.len() == 1 { "name" } else { "names" };
        let now = now.split_whitespace().collect::<Vec<_>>().join(" ");
        Self {
            tool: TOOL_TEAM_FORM.to_owned(),
            summary: format!(
                "New {plural} {} in contract `{contract}`\nNow: {now}",
                names.join(", ")
            ),
            input: json!({ "form": form, "contract": contract, "signature": signature })
                .to_string(),
            reason: String::new(),
        }
    }

    /// Asks for access to a command, and says `why` (decision `0102`). It
    /// names no command: the user writes that.
    #[must_use]
    pub fn access(why: &str) -> Self {
        Self {
            tool: TOOL_REQUEST_ACCESS.to_owned(),
            summary: why.to_owned(),
            input: String::new(),
            reason: String::new(),
        }
    }

    /// Asks whether the allowed `command` may run again: a file it names
    /// changed. The agent wrote none of it.
    #[must_use]
    pub fn changed(command: &str) -> Self {
        Self {
            tool: TOOL_REQUEST_ACCESS.to_owned(),
            summary: String::new(),
            input: command.to_owned(),
            reason: String::new(),
        }
    }

    /// The command of [`Self::changed`].
    #[must_use]
    pub fn changed_command(&self) -> Option<&str> {
        (self.is_access() && !self.input.is_empty()).then_some(&*self.input)
    }

    /// Whether it asks for access to a command. No yes is enough for it.
    #[must_use]
    pub fn is_access(&self) -> bool {
        self.tool == TOOL_REQUEST_ACCESS
    }

    /// The contract whose new name it asks for.
    fn name_for(&self) -> Option<String> {
        if self.tool != TOOL_TEAM_FORM {
            return None;
        }
        let input: Value = serde_json::from_str(&self.input).ok()?;
        input["contract"].as_str().map(str::to_owned)
    }

    /// What its agent hears of the user's answer.
    #[must_use]
    pub fn told(&self, allow: bool) -> String {
        let Self { tool, input, .. } = self;
        if allow {
            format!(
                "The user allowed this call, once. Make it again now, exactly the same:\n\
                 {tool} {input}"
            )
        } else {
            format!("The user did not allow this call. Do your task without it:\n{tool} {input}")
        }
    }

    /// Whether both do the same. The reason changes nothing, so another one
    /// is no second question. Neither does the summary, except where it is
    /// all that the user reads: for a new name, and with no input.
    fn does_as(&self, other: &Self) -> bool {
        let is_summary_read = self.tool == TOOL_TEAM_FORM || self.input.is_empty();
        self.tool == other.tool
            && self.input == other.input
            && (!is_summary_read || self.summary == other.summary)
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Ask {
    call: Call,
    answer: Answer,
}

/// The calls of one agent that wait for the user, and those with a yes that
/// it did not use yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Asks(Vec<Ask>);

impl Asks {
    /// Those that wait for the user, the first one first.
    pub fn open(&self) -> impl Iterator<Item = &Call> {
        let open = self.0.iter().filter(|ask| ask.answer == Answer::Open);
        open.map(|ask| &ask.call)
    }

    /// The agent wants to make `call`. Uses up the user's yes to it, if there
    /// is one, and otherwise keeps it for the user.
    pub fn ask(&mut self, call: Call) -> Asked {
        // It has its own way in, with its own limits.
        if call.is_access() {
            return Asked::TooMany;
        }
        if let Some(at) = self.0.iter().position(|ask| ask.call.does_as(&call)) {
            if self.0[at].answer == Answer::Open {
                return Asked::Waits;
            }
            self.0.remove(at);
            return Asked::Allowed;
        }
        if self.open().count() >= MAX_ASKS {
            return Asked::TooMany;
        }
        self.wait(call);
        Asked::Waits
    }

    /// The agent needs the user for a command: `call` is a [`Call::access`]
    /// or a [`Call::changed`]. Whether the user is asked: not twice, nor when
    /// as many requests wait as `limits` lets, or it `asked` too many.
    pub fn request(&mut self, call: Call, asked: &mut usize, limits: AccessLimits) -> bool {
        let waiting = self.open().filter(|call| call.is_access()).count();
        let known = self.open().any(|open| *open == call);
        if known || waiting >= limits.waiting || *asked >= limits.each_task {
            return false;
        }
        *asked += 1;
        self.wait(call);
        true
    }

    /// The user answered the request `call`.
    ///
    /// # Errors
    ///
    /// When no such request waits.
    pub fn answer_request(&mut self, call: &Call) -> Result<(), TeamError> {
        let is_it = |ask: &Ask| ask.call.is_access() && ask.call == *call;
        let at = self.0.iter().position(is_it).ok_or(TeamError::NotAsked)?;
        self.0.remove(at);
        Ok(())
    }

    fn wait(&mut self, call: Call) {
        self.0.push(Ask {
            call,
            answer: Answer::Open,
        });
    }

    /// The user answers `call`. A yes is for this call only, once.
    ///
    /// # Errors
    ///
    /// When no such call waits.
    pub fn answer(&mut self, call: &Call, allow: bool) -> Result<(), TeamError> {
        // A yes alone never answers a request for access.
        let is_it =
            |ask: &Ask| ask.answer == Answer::Open && ask.call == *call && !ask.call.is_access();
        let at = self.0.iter().position(is_it).ok_or(TeamError::NotAsked)?;
        if allow {
            self.0[at].answer = Answer::Allowed;
        } else {
            self.0.remove(at);
        }
        Ok(())
    }

    /// The agent starts a turn: a yes that it knew of and did not use is
    /// over.
    pub fn starts_turn(&mut self) {
        self.0.retain(|ask| ask.answer != Answer::Told);
    }

    /// The agent heard every answer.
    pub fn are_known(&mut self) {
        for ask in &mut self.0 {
            if ask.answer == Answer::Allowed {
                ask.answer = Answer::Told;
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

/// How many requests for access reach the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessLimits {
    /// Of one agent, at once.
    pub waiting: usize,
    /// For one task, in all.
    pub each_task: usize,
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
        self.asks.open()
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
        Ok(self.work_mut(&task)?.asks.ask(call))
    }

    /// `agent` needs the user for a command: `call` is a [`Call::access`] or
    /// a [`Call::changed`]. Whether the user is asked, which the agent must
    /// not know.
    ///
    /// # Errors
    ///
    /// When the agent has no task.
    pub fn request_access(
        &mut self,
        agent: &str,
        call: Call,
        limits: AccessLimits,
    ) -> Result<bool, TeamError> {
        let task = self.task_of(agent).ok_or(TeamError::NotItsAgent)?;
        let task = task.to_owned();
        let work = self.work_mut(&task)?;
        Ok(work.asks.request(call, &mut work.access_asked, limits))
    }

    /// The user answered the request `call` of the agent of `task`. It hears
    /// `news`, and without any just goes on: a no is never told.
    ///
    /// # Errors
    ///
    /// When no such request waits.
    pub fn answer_access(
        &mut self,
        task: &str,
        call: &Call,
        news: Option<String>,
    ) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        work.asks.answer_request(call)?;
        work.mail.letters.extend(news);
        Ok(())
    }

    /// `agent` needs the user's yes for a new name, one request at a time
    /// for each contract.
    ///
    /// # Errors
    ///
    /// When the agent has no task, or asks for another name already.
    pub fn ask_name(&mut self, agent: &str, call: Call) -> Result<Asked, TeamError> {
        let task = self.task_of(agent).ok_or(TeamError::NotItsAgent)?;
        let contract = call.name_for();
        let other = self.work.get(task).is_some_and(|work| {
            work.asks()
                .any(|open| open.name_for() == contract && !open.does_as(&call))
        });
        if other {
            return Err(TeamError::NameAsked);
        }
        self.ask_user(agent, call)
    }

    /// Whether the agent of `task` waits for the user to say whether it may
    /// send what it has to say about `contract`.
    pub(super) fn asks_name(&self, task: &str, contract: &str) -> bool {
        let work = self.work.get(task);
        work.is_some_and(|work| {
            work.asks()
                .any(|call| call.name_for().as_deref() == Some(contract))
        })
    }

    /// The talk about `contract` moved on, so no request for a name in it is
    /// about what there is now.
    pub(super) fn drop_names(&mut self, contract: &str) {
        for work in self.work.values_mut() {
            let asks = &mut work.asks.0;
            asks.retain(|ask| ask.call.name_for().as_deref() != Some(contract));
        }
    }

    /// The user answers `call` of the agent of `task`, which hears it when it
    /// goes on. A yes is for this call only, once.
    ///
    /// # Errors
    ///
    /// When no such call waits.
    pub fn answer_ask(&mut self, task: &str, call: &Call, allow: bool) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        work.asks.answer(call, allow)?;
        work.mail.letters.push(call.told(allow));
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
            work.asks.starts_turn();
        }
    }

    /// The agent of `task` read its letters, so it knows every answer.
    pub(super) fn knows_answers(&mut self, task: &str) {
        if let Some(work) = self.work.get_mut(task) {
            work.asks.are_known();
        }
    }
}
