//! The tools an agent has besides its own.

use std::sync::Arc;

use super::Start;
use crate::agent_accepted::{AcceptedCode, WithAcceptedCode};
use crate::agent_help::WithHelp;
use crate::agent_mcp_service::AgentToolService;
use crate::agent_memory_search::{AgentNotes, WithNotes};
use crate::agent_pull_request::WithPullRequests;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::agent_team_forms::WithTeamForms;
use crate::allowed::request_tool::WithRequests;
use crate::project_chat::tools::{ProjectOfChat, ReadingTools};
use crate::supervisor::Supervisor;
use crate::supervisor_team_talk::AgentTalk;

/// What the tools of one agent have in common.
type Shared<'a> = (
    &'a Arc<AcceptedCode>,
    Option<&'a Arc<AgentNotes>>,
    &'a Arc<TurnMode>,
    &'a Arc<AgentStats>,
);

/// An agent that only reads.
pub(crate) struct Reads {
    /// What it hears when its conversation starts.
    pub(super) told: Option<String>,
    /// It answers in the project's chat, so it may look at the other agents
    /// and at the messages there.
    pub(super) in_project_chat: bool,
}

impl Reads {
    /// An agent of the project's chat, which hears `told`.
    pub(crate) const fn project(told: Option<String>) -> Self {
        Self {
            told,
            in_project_chat: true,
        }
    }

    /// An agent that reads nothing but the project's files.
    pub(crate) const fn files() -> Self {
        Self {
            told: None,
            in_project_chat: false,
        }
    }
}

impl Supervisor {
    /// An agent's own `tools`, with what it shares with others: its requests
    /// for access, accepted code, the talk of its team, Ruvi's help, the
    /// project's notes and its wish for a pull request. The project's chat keeps only those that read.
    pub(super) fn shared_tools(
        &self,
        start: &Start<'_>,
        tools: Arc<dyn AgentToolService>,
        (accepted, notes, mode, stats): Shared<'_>,
    ) -> Arc<dyn AgentToolService> {
        let root = start.store.repo_root().to_path_buf();
        // The forms that the agent can send, once it is in a team.
        let talk = AgentTalk {
            supervisor: self.clone(),
            root: root.clone(),
            agent: start.worktree.id.clone(),
        };
        let asks = Box::new(talk.clone());
        let tools = WithRequests::new(tools, asks, Arc::clone(mode), Arc::clone(stats));
        let tools = Arc::new(WithAcceptedCode::new(Arc::new(tools), Arc::clone(accepted)));
        let tools = Arc::new(WithTeamForms::new(tools, Box::new(talk), Arc::clone(stats)));
        let tools = WithHelp::new(tools, self.help.clone(), Arc::clone(stats));
        let tools = with_notes(Arc::new(tools), notes, (mode, stats), start.is_new_talk());
        let tools = WithPullRequests::new(tools, Arc::clone(mode), Arc::clone(stats));
        let tools: Arc<dyn AgentToolService> = Arc::new(tools);
        let Some(reads) = &start.reads else {
            return tools;
        };
        let project = reads.in_project_chat.then(|| ProjectOfChat {
            supervisor: self.clone(),
            root,
            chat: start.hold.key().clone(),
        });
        Arc::new(ReadingTools::new(tools, project))
    }
}

/// `tools`, with that of the project's memory when it is on. A conversation
/// that is new also starts with the titles that fit it.
fn with_notes(
    tools: Arc<dyn AgentToolService>,
    notes: Option<&Arc<AgentNotes>>,
    (mode, stats): (&Arc<TurnMode>, &Arc<AgentStats>),
    is_new_talk: bool,
) -> Arc<dyn AgentToolService> {
    let Some(notes) = notes else {
        return tools;
    };
    if is_new_talk {
        notes.begin();
    }
    Arc::new(WithNotes::new(
        tools,
        Arc::clone(notes),
        Arc::clone(mode),
        Arc::clone(stats),
    ))
}
