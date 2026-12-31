//! The `team_form` tool: the agents of a team tell each other what the
//! harness allows (`docs/collective-design.md` §6, decision `0043`).
//!
//! An agent fills in a form and never writes a message. Only the agent of a
//! task sees the tool. What others have for it comes with the answer of the
//! next tool it calls.

use std::sync::Arc;

use collective::team::HelpReason;
pub use collective::team::TOOL_TEAM_FORM;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_mcp_service::{AgentToolService, McpCaller, TOOLS_CALL, TOOLS_LIST};
use crate::agent_output_read::{tool_error, tool_text};
use crate::agent_stats::AgentStats;

/// What an agent can say.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "form", rename_all = "snake_case", deny_unknown_fields)]
pub enum Form {
    /// The owner of a contract asks for another signature.
    ChangeContract { contract: String, signature: String },
    /// A change fits.
    Accept { contract: String },
    /// A change does not fit: `test` would fail.
    Refuse { contract: String, test: String },
    /// Another signature instead.
    Counter { contract: String, signature: String },
    /// Whether a contract is written.
    AskReady { contract: String },
    /// Which task owns a contract or a place in the code.
    AskOwner { of: String },
    /// Whether a test fails.
    AskTest { test: String },
    /// The accepted work of `task` can't be built on: `test` fails.
    RefuseWork { task: String, test: String },
    /// The agent can't go on.
    Help { reason: HelpReason },
}

/// Takes the forms of one agent, and has its letters.
pub trait TeamTalk: Send + Sync {
    /// Whether the agent has a task of a team now.
    fn has_task(&self) -> bool;
    /// What the agent wrote right before the form it sends now, empty when
    /// it gave no reason.
    fn reason(&self) -> String;
    /// Does what `form` says, and answers the agent. The user reads `reason`
    /// when it needs their yes, and no other agent does.
    ///
    /// # Errors
    /// Why it can't, for the agent.
    fn send(&self, form: Form, reason: String) -> Result<String, String>;
    /// What others have for the agent, which reads it now.
    fn letters(&self) -> Option<String>;
}

/// An agent's tools, with `team_form` while it has a task of a team.
pub struct WithTeamForms {
    tools: Arc<dyn AgentToolService>,
    talk: Box<dyn TeamTalk>,
    stats: Arc<AgentStats>,
}

impl WithTeamForms {
    /// `tools`, with the forms that `talk` takes.
    #[must_use]
    pub fn new(
        tools: Arc<dyn AgentToolService>,
        talk: Box<dyn TeamTalk>,
        stats: Arc<AgentStats>,
    ) -> Self {
        Self { tools, talk, stats }
    }

    fn fill_in(&self, arguments: &Value) -> Value {
        if !self.talk.has_task() {
            return tool_error("team_form is not available to this agent");
        }
        // Also for a form that is refused, so the next one can't have it.
        let reason = self.talk.reason();
        let form = Form::deserialize(arguments).map_err(|err| err.to_string());
        match form.and_then(|form| self.talk.send(form, reason)) {
            Ok(text) => tool_text(&text),
            Err(line) => tool_error(&line),
        }
    }

    fn call(&self, caller: &McpCaller, message: &Value) -> Option<Value> {
        if message["params"]["name"] != TOOL_TEAM_FORM {
            return self.tools.handle(caller, message);
        }
        let id = message.get("id")?;
        let arguments = &message["params"]["arguments"];
        let result = self.fill_in(arguments);
        self.stats.record_call(TOOL_TEAM_FORM, arguments, &result);
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }
}

impl AgentToolService for WithTeamForms {
    fn handle(&self, caller: &McpCaller, message: &Value) -> Option<Value> {
        if message["method"] == TOOLS_LIST {
            let mut answer = self.tools.handle(caller, message)?;
            if let Some(tools) = answer
                .pointer_mut("/result/tools")
                .and_then(Value::as_array_mut)
                && self.talk.has_task()
            {
                tools.push(definition());
            }
            return Some(answer);
        }
        if message["method"] != TOOLS_CALL {
            return self.tools.handle(caller, message);
        }
        let mut answer = self.call(caller, message)?;
        // A refused call has no content: the letters wait for the next one.
        if let Some(content) = answer
            .pointer_mut("/result/content")
            .and_then(Value::as_array_mut)
            && let Some(letters) = self.talk.letters()
        {
            content.push(json!({ "type": "text", "text": letters }));
        }
        Some(answer)
    }
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    let text = json!({ "type": "string" });
    json!({
        "name": TOOL_TEAM_FORM,
        "description": "Talk to the other agents of your team, only when your task needs it. \
            Forms: `change_contract` (contract, signature) asks those that use a contract you \
            write to take another signature; \
            `accept` (contract), `refuse` (contract, test that would fail) and `counter` \
            (contract, signature) answer such a question; \
            `ask_ready` (contract), `ask_owner` (of: a contract, or a place such as \
            `src/a.rs::Store::save`) and `ask_test` (test) are answered at once; \
            `refuse_work` (task, test that fails) when you can't build on accepted work you got; \
            `help` (reason) when you can't go on, which closes you. \
            A new name in a signature waits for the user's yes, so use names that exist when \
            you can, and call a parameter `_`.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "form": { "enum": [
                    "change_contract", "accept", "refuse", "counter", "ask_ready", "ask_owner",
                    "ask_test", "refuse_work", "help"
                ] },
                "contract": text,
                "signature": text,
                "test": text,
                "task": text,
                "of": text,
                "reason": { "enum": [
                    "contract_does_not_fit", "test_cannot_pass", "needs_other_code", "lost"
                ] }
            },
            "required": ["form"]
        }
    })
}

#[cfg(test)]
#[path = "agent_team_forms_tests.rs"]
mod tests;
