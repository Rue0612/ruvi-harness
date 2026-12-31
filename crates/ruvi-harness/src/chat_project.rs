//! The project's one chat (harness decision `0110`): what is not as in the
//! chat of an agent. Its agent only reads and starts for each answer, so
//! there is no mode to choose, nothing to review and nobody to wake.

use std::path::{Path, PathBuf};

use ruvi_harnessd::project_chat::{PROJECT_CHAT, TITLE};
use ruvi_plugin_sdk::protocol::{InputRef, UiInputKeyParams};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use super::ai::{CHANGE_AI, choice, show_status};
use super::{Chats, INPUT_PLACEHOLDER, TAB_TITLE_PREFIX, Target};
use crate::chat_history::place;
use crate::daemon::{Daemon, DaemonClient};
use crate::models_rows::Choice;
use crate::models_view::ask;
use ruvi_harnessd::client::ClientError;

/// Shown, dimmed, while its box is empty, here and in the start screen.
pub(crate) const PLACEHOLDER: &str = "Message the project; Enter sends";

impl Target {
    /// The chat of the project at `root`.
    #[must_use]
    pub fn of_project(root: PathBuf, socket: Daemon) -> Self {
        Self {
            id: PROJECT_CHAT.to_owned(),
            project_root: root,
            socket,
        }
    }

    /// The chat of the agent `id` of the same project.
    #[must_use]
    pub fn agent(&self, id: &str) -> Self {
        Self {
            id: id.to_owned(),
            ..self.clone()
        }
    }

    /// Whether this is the project's chat.
    #[must_use]
    pub fn is_project(&self) -> bool {
        self.id == PROJECT_CHAT
    }

    /// The title of its tab.
    pub(super) fn title(&self) -> String {
        if self.is_project() {
            TITLE.to_owned()
        } else {
            format!("{TAB_TITLE_PREFIX} {}", self.id)
        }
    }

    pub(super) fn placeholder(&self) -> &'static str {
        if self.is_project() {
            PLACEHOLDER
        } else {
            INPUT_PLACEHOLDER
        }
    }

    /// Where the files are that the chat names: those of the user in the
    /// project's chat, whose agent only has a copy, or else its agent's.
    pub(super) fn files(&self, worktree: &Path) -> PathBuf {
        if self.is_project() {
            self.project_root.clone()
        } else {
            worktree.to_owned()
        }
    }
}

/// What the daemon says about a project's chat.
pub(crate) struct ProjectChat {
    pub(crate) is_there: bool,
    pub(crate) ai: Option<Choice>,
}

/// Asks for the chat of `target`'s project, which is made with `create`.
/// Blocks on the daemon.
pub(crate) fn look(target: &Target, create: bool) -> Result<ProjectChat, ClientError> {
    let params = json!({ "repoPath": target.project_root, "create": create });
    let found = DaemonClient::new(&target.socket).call("project_chat/open", &params)?;
    Ok(ProjectChat {
        is_there: found["isThere"] == true,
        ai: choice(&found, "agent"),
    })
}

/// Makes the project's chat, and says which directory its agent reads.
/// Blocks on the daemon.
pub(crate) fn create(target: &Target) -> Result<PathBuf, String> {
    look(target, true).map_err(|err| crate::home_facts::told(&err))?;
    place(target)
}

/// The AI that answers in the project's chat.
pub(super) async fn answers(target: &Target) -> Option<Choice> {
    let params = json!({ "repoPath": target.project_root });
    let found = ask(&target.socket, "project_chat/open", params).await;
    choice(&found.ok()?, "agent")
}

impl Chats {
    /// Whether a `ui/input/key` asks for another AI in the project's chat.
    pub fn asks_project_ai(&self, params: &Value) -> bool {
        let Ok(UiInputKeyParams {
            input: InputRef(input),
            action,
        }) = serde_json::from_value(params.clone())
        else {
            return false;
        };
        let chats = self.lock();
        let chat = chats.get(&input).filter(|_| action == CHANGE_AI);
        chat.is_some_and(|chat| chat.target.is_project())
    }

    /// Shows in the open chats of projects which AI answers now.
    pub async fn project_ai_changed(&self, host: &Host) {
        let open: Vec<(u64, Target)> = self
            .lock()
            .iter()
            .filter(|(_, chat)| chat.target.is_project())
            .map(|(input, chat)| (*input, chat.target.clone()))
            .collect();
        for (input, target) in open {
            let ai = answers(&target).await;
            if let Some(chat) = self.lock().get_mut(&input) {
                chat.ai = ai;
                show_status(host, input, &chat.target, chat.mode, chat.ai.as_ref());
            }
        }
    }
}

#[cfg(test)]
#[path = "chat_project_tests.rs"]
mod tests;
