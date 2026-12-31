//! What `agent/prompt` takes.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::Value;

use crate::agent_chat_read::MarkedMessage;
use crate::project_chat::opened::Message;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentPromptParams {
    pub(crate) repo_path: PathBuf,
    pub(crate) id: String,
    pub(crate) prompt: String,
    #[serde(default, with = "crate::optional_mode")]
    pub(crate) mode: Option<ExecutionMode>,
    /// Ask the client with `agent/confirm` when a tool needs permission
    /// (harness ADR `0004`); without it every such tool is denied.
    #[serde(default)]
    pub(crate) confirm: bool,
    /// Keep the turn for `turn/watch` until the client says with
    /// `turn/saved` that its blocks are saved (decision 0077).
    #[serde(default)]
    pub(crate) keep: bool,
    /// Set to drop the prompt if it is still waiting for the turn before it.
    #[serde(skip)]
    pub(crate) cancelled: Option<Arc<AtomicBool>>,
    /// Set in the project's chat, whose agent opens others for this message.
    #[serde(skip)]
    pub(crate) message: Option<Arc<Message>>,
    /// The editor's `editor/diagnostics` entries, read by the client when it
    /// sent this prompt; the worktree's part is what `lsp_diagnostics` shows
    /// for the turn. Missing means none this turn.
    #[serde(default)]
    pub(crate) diagnostics: Option<Value>,
    /// The chat messages this prompt replies to: all `chat_read` shows for
    /// the turn.
    #[serde(default)]
    pub(crate) marked: Vec<MarkedMessage>,
    /// The id of the goal the message is about, only in the project's chat
    /// (decision `0130`). Without one it is about the whole project.
    #[serde(default)]
    pub(crate) goal: Option<String>,
    /// Image files the user sends with the message.
    #[serde(default)]
    pub(crate) images: Vec<PathBuf>,
}
