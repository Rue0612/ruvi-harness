//! What `chat.json` says about a chat.

use serde::{Deserialize, Serialize};

use crate::project_chat::opened::Opened;

/// A chat, as `chat.json` keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    /// The agent's id, which is also the chat's.
    pub id: String,
    /// The agent's name in the config.
    pub backend: String,
    /// The provider's session, to go on with.
    pub session_id: String,
    /// The first message, on one line. A chat without one has nothing to
    /// keep.
    #[serde(default)]
    pub title: Option<String>,
    /// When it was used last, in seconds of Unix time.
    pub last_used: u64,
    /// Its worktree was made again and the agent was not told yet.
    #[serde(default)]
    pub remade: bool,
    /// The commit the user's reviews of the agent's work got to: the next
    /// review starts there.
    #[serde(default)]
    pub reviewed: Option<String>,
    /// They also got to the test that judged the work.
    #[serde(default)]
    pub reviewed_test: bool,
    /// The AI model the agent runs, or `None` for the one it uses by itself.
    #[serde(default)]
    pub model: Option<String>,
    /// Another agent took over and was not told the conversation yet.
    #[serde(default)]
    pub unread: bool,
    /// Why it was not told, when it is `unread`.
    #[serde(default)]
    pub why_unread: WhyUnread,
    /// Which of its memories the agent has: one that takes over starts with
    /// a new one.
    #[serde(default)]
    pub memory: u32,
    /// Who the agent works for.
    #[serde(default)]
    pub works_for: WorksFor,
    /// The id of the plan's task it works on (decision `0119`).
    #[serde(default)]
    pub plan_task: Option<String>,
    /// How big the provider's conversation is. Only the project's chat keeps
    /// it.
    #[serde(default)]
    pub talk: Talk,
    /// Set when the project's chat opened its agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<Opened>,
}

impl Chat {
    /// Whether the provider has a session to go on with: it had a turn.
    #[must_use]
    pub const fn has_session(&self) -> bool {
        self.title.is_some() && !self.unread
    }

    /// The provider's id of its conversation, once one started.
    #[must_use]
    pub fn session(&self) -> Option<String> {
        self.has_session().then(|| self.session_id.clone())
    }
}

/// The size of the conversation that a provider has (decision `0110`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Talk {
    /// The answers in it.
    pub answers: u32,
    /// About how many tokens the model read last to go on with it, or 0 when
    /// its agent doesn't say.
    pub tokens: u64,
}

/// Why the agent of a chat has to be told its conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhyUnread {
    /// It takes over from another one.
    #[default]
    TookOver,
    /// Its provider lost the conversation (decision `0138`).
    Lost,
}

/// A team's agent runs only while it is used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorksFor {
    #[default]
    User,
    Team,
}
