//! What a running turn sends back to the client: its output as `agent/output`
//! notifications (harness decision `0005`) and its `agent/confirm` asks
//! (harness ADR `0004`).
//!
//! The text is untrusted agent output, passed on as data and bounded per
//! notification and per turn. The `agent/prompt` response still carries the
//! whole reply.

use std::sync::{Mutex, PoisonError};

pub use collective::compact::floor_char_boundary;
use serde_json::{Value, json};

use crate::agent_confirm::{ConfirmContext, SUMMARY_LIMIT, decide};
use crate::agent_team::{AGENT_TEAM, TOOL_PROPOSE_TEAM, TeamChoice, TeamQuestion};
use crate::backend::permission::{
    PermissionDecision, PermissionRequest, TOO_LONG_MESSAGE, cut_chars,
};
use crate::backend::{AgentEvent, TurnHooks};
use crate::hidden_chars::show_hidden;
use crate::peer::{AGENT_OUTPUT, PeerAsk};
use crate::project_chat::PROJECT_CHAT;
use crate::project_chat::opened::{OPENED_OUTPUT, WOKE_OUTPUT};
use crate::project_chat::tools::TOOL_OPEN_AGENT;

/// Most output text in one `agent/output` notification, in bytes.
pub const CHUNK_LIMIT_BYTES: usize = 4 * 1024;
/// Most output text streamed for one turn, in bytes.
pub const TURN_OUTPUT_LIMIT_BYTES: usize = 1024 * 1024;
/// `status` text sent once a turn reaches [`TURN_OUTPUT_LIMIT_BYTES`].
const LIMIT_NOTICE: &str = "live output limit reached; the whole reply comes when the turn ends";

/// The `kind` of one `agent/output` notification.
#[derive(Clone, Copy)]
enum OutputKind {
    Text,
    Tool,
    Status,
    /// An agent that the turn opened.
    Opened,
    /// Why the project's chat answers although the user wrote nothing.
    Woke,
}

impl OutputKind {
    const fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Tool => "tool",
            Self::Status => "status",
            Self::Opened => OPENED_OUTPUT,
            Self::Woke => WOKE_OUTPUT,
        }
    }
}

/// The client's side of one turn.
pub struct TurnRelay<'a, 'p> {
    ctx: ConfirmContext<'a>,
    turn: u64,
    peer: Option<&'a mut (dyn PeerAsk + 'p)>,
    confirm: bool,
    streamed: usize,
    limited: bool,
}

impl<'a, 'p> TurnRelay<'a, 'p> {
    /// Relays turn number `turn` to `peer`. Tool asks reach the peer only
    /// with `confirm`.
    #[must_use]
    pub fn new(
        ctx: ConfirmContext<'a>,
        turn: u64,
        peer: Option<&'a mut (dyn PeerAsk + 'p)>,
        confirm: bool,
    ) -> Self {
        Self {
            ctx,
            turn,
            peer,
            confirm,
            streamed: 0,
            limited: false,
        }
    }

    /// Asks the user whether one agent or a team does the work. Choosing
    /// writes nothing, so a Plan turn asks too, and so does the project's
    /// chat, which asks for no permission.
    pub fn choose(&mut self, question: &TeamQuestion) -> Option<TeamChoice> {
        let may_ask = self.confirm || self.ctx.info.id == PROJECT_CHAT;
        let peer = self.peer.as_deref_mut().filter(|_| may_ask)?;
        let _asking = self.ctx.activity.asking(&PermissionRequest {
            tool: TOOL_PROPOSE_TEAM.to_owned(),
            summary: String::new(),
            input: Value::Null,
        });
        let timeout = self.ctx.timeout;
        let params = json!({
            "id": self.ctx.info.id,
            "goal": question.goal,
            "tasks": question.tasks,
            "atOnce": question.at_once,
            "speedupPercent": question.speedup_percent,
            "timeoutSecs": timeout.as_secs(),
        });
        TeamChoice::read(&peer.ask(AGENT_TEAM, &params, timeout)?)
    }

    /// Names an agent that the turn opened. Whatever the turn said, its chat
    /// has to show it.
    pub fn opened(&mut self, agent: &str) {
        self.notify(OutputKind::Opened, agent);
    }

    /// Says `why` the turn runs, when that is no message of the user.
    pub fn woke(&mut self, why: Option<&str>) {
        if let Some(why) = why {
            self.notify(OutputKind::Woke, why);
        }
    }

    /// Shows `line`, which the harness wrote, as a notice in the chat.
    pub fn tell(&mut self, line: &str) {
        self.stream(OutputKind::Status, line);
    }

    /// Sends `text` in chunks, up to what is left of the turn's limit.
    fn stream(&mut self, kind: OutputKind, text: &str) {
        if self.limited {
            return;
        }
        let left = TURN_OUTPUT_LIMIT_BYTES - self.streamed;
        let mut rest = &text[..floor_char_boundary(text, left)];
        self.limited = rest.len() < text.len();
        self.streamed += rest.len();
        while !rest.is_empty() {
            let (chunk, tail) = rest.split_at(floor_char_boundary(rest, CHUNK_LIMIT_BYTES));
            self.notify(kind, chunk);
            rest = tail;
        }
        if self.limited {
            self.notify(OutputKind::Status, LIMIT_NOTICE);
        }
    }

    fn notify(&mut self, kind: OutputKind, text: &str) {
        if let Some(peer) = self.peer.as_deref_mut() {
            peer.notify(
                AGENT_OUTPUT,
                &json!({
                    "id": self.ctx.info.id,
                    "turn": self.turn,
                    "kind": kind.name(),
                    "text": text,
                }),
            );
        }
    }
}

/// A relay shared by the turn and the thread that answers its tools' asks,
/// so the client sees one question at a time.
impl TurnHooks for &Mutex<TurnRelay<'_, '_>> {
    fn permission(&mut self, request: &PermissionRequest) -> PermissionDecision {
        self.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .permission(request)
    }

    fn event(&mut self, event: &AgentEvent) {
        self.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .event(event);
    }
}

impl TurnHooks for TurnRelay<'_, '_> {
    fn permission(&mut self, request: &PermissionRequest) -> PermissionDecision {
        let peer = if self.confirm {
            self.peer.as_deref_mut()
        } else {
            None
        };
        let decision = decide(&self.ctx, peer, request);
        if decision == PermissionDecision::TooLong {
            let tool = cut_chars(&show_hidden(&request.tool), SUMMARY_LIMIT);
            self.stream(
                OutputKind::Status,
                &format!("`{tool}` was refused: {TOO_LONG_MESSAGE}"),
            );
        }
        decision
    }

    fn event(&mut self, event: &AgentEvent) {
        self.ctx.activity.saw(event);
        match event {
            AgentEvent::TextDelta { text } => self.stream(OutputKind::Text, text),
            // The line of the agent it opens says more.
            AgentEvent::ToolCall { tool, .. } if opens_agent(&self.ctx.info.id, tool) => {}
            AgentEvent::ToolCall { tool, summary } => {
                self.stream(OutputKind::Tool, &tool_line(tool, summary));
            }
            // Who asked for the turn tells that the plan ran out.
            AgentEvent::QuotaExhausted(_)
            | AgentEvent::Usage { .. }
            | AgentEvent::Completed { .. } => {}
        }
    }
}

/// Whether `tool` of the agent `id` opens an agent, which only the project's
/// chat can. A driver may put the server's name before the tool's.
fn opens_agent(id: &str, tool: &str) -> bool {
    id == PROJECT_CHAT && tool.rsplit("__").next() == Some(TOOL_OPEN_AGENT)
}

/// `tool: summary`, or the tool alone when the summary adds nothing.
pub(crate) fn tool_line(tool: &str, summary: &str) -> String {
    let tool = cut_chars(tool, SUMMARY_LIMIT);
    let summary = cut_chars(summary, SUMMARY_LIMIT);
    if summary.is_empty() || summary == tool {
        tool
    } else {
        format!("{tool}: {summary}")
    }
}

#[cfg(test)]
#[path = "agent_output_tests.rs"]
mod tests;
