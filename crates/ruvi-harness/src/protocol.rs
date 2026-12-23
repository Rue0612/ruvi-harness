//! The part of Ruvi's plugin API (protocol version 1) that this plugin uses.
//!
//! Field names and shapes follow Ruvi's `:help plugin-api`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Plugin protocol version this plugin speaks.
pub const PROTOCOL_VERSION: u32 = 1;

/// JSON-RPC error code for a method nobody implements.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC error code for parameters that do not fit the method.
pub const INVALID_PARAMS: i64 = -32602;

/// Method names, as in Ruvi's `ruvi_protocols::plugin::methods`.
pub mod methods {
    pub const INITIALIZE: &str = "initialize";
    pub const INITIALIZED: &str = "initialized";
    pub const SHUTDOWN: &str = "shutdown";
    pub const EXIT: &str = "exit";
    pub const COMMAND_RUN: &str = "command/run";
    pub const COMMAND_COMPLETE: &str = "command/complete";
    pub const LOG: &str = "log";
    pub const UI_NOTIFY: &str = "ui/notify";
    pub const TAB_OPEN: &str = "tab/open";
    pub const UI_CONFIRM: &str = "ui/confirm";
    pub const UI_INPUT_OPEN: &str = "ui/input/open";
    pub const UI_INPUT_SUBMIT: &str = "ui/input/submit";
    pub const UI_INPUT_CLOSED: &str = "ui/input/closed";
    pub const EDITOR_STREAM_OPEN: &str = "editor/stream/open";
    pub const EDITOR_STREAM_WRITE: &str = "editor/stream/write";
    pub const EDITOR_STREAM_CLOSE: &str = "editor/stream/close";
    pub const EDITOR_STATE: &str = "editor/state";
    pub const EDITOR_TEXT: &str = "editor/text";
    pub const EDITOR_DIAGNOSTICS: &str = "editor/diagnostics";
    pub const REVIEW_PROPOSE: &str = "review/propose";
    pub const UI_FLOW_OPEN: &str = "ui/flow/open";
    pub const UI_FLOW_UPDATE: &str = "ui/flow/update";
    pub const CHAT_APPEND: &str = "chat/append";
    pub const CHAT_WRITE: &str = "chat/write";
}

/// Minimal grants this thin UI plugin needs inside Ruvi's sandbox (ADR 0015),
/// as named in the plugin's `allow` list.
pub const REQUIRED_GRANTS: &[&str] = &[
    "ui",
    "review",
    "editor-read",
    "project-read",
    "listen-local",
];

/// `initialize` parameters (Ruvi -> plugin).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub protocol_version: u32,
    #[serde(default)]
    pub granted: Vec<String>,
    pub data_dir: PathBuf,
    #[serde(default)]
    pub root: Option<PathBuf>,
    /// The `config` table of the plugin's `[plugin.<name>]` entry.
    #[serde(default)]
    pub config: Value,
}

/// `command/run` parameters.
#[derive(Clone, Debug, Deserialize)]
pub struct CommandRunParams {
    pub name: String,
    #[serde(default)]
    pub args: String,
}

/// `command/complete` parameters: what is typed after the command name, up to
/// the cursor.
#[derive(Clone, Debug, Deserialize)]
pub struct CommandCompleteParams {
    pub name: String,
    #[serde(default)]
    pub args: String,
}

/// `ui/notify` parameters.
#[derive(Clone, Debug, Serialize)]
pub struct NotifyParams {
    pub message: String,
    pub level: Level,
}

/// How a message is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// `tab/open` parameters.
#[derive(Clone, Debug, Serialize)]
pub struct TabOpenParams {
    pub root: PathBuf,
    pub title: String,
    /// Show a transcript buffer the plugin owns (Ruvi ADR 0022).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub transcript: bool,
    /// Show a chat Ruvi draws from typed blocks (Ruvi ADR 0032).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub chat: bool,
}

/// What a chat block is (Ruvi ADR 0032); Ruvi picks its look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatBlockKind {
    User,
    Agent,
    Tool,
    TurnMeta,
    Review,
    ReviewEnded,
    Question,
    Permission,
    Notice,
}

/// One chat block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChatBlock {
    pub id: u64,
    pub kind: ChatBlockKind,
    pub text: String,
}

/// `chat/append` parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChatAppendParams {
    pub tab: u64,
    pub blocks: Vec<ChatBlock>,
}

/// `chat/write` parameters: text added at the end of a block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChatWriteParams {
    pub tab: u64,
    pub block: u64,
    pub text: String,
}

/// One answer in a `ui/confirm` dialog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConfirmChoice {
    pub id: String,
    pub label: String,
}

/// `ui/confirm` parameters: a question in Ruvi's standard choice dialog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmParams {
    pub title: String,
    pub message: String,
    pub choices: Vec<ConfirmChoice>,
    pub cancel_id: Option<String>,
}

/// `ui/confirm` result.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ConfirmResult {
    #[serde(default)]
    pub choice: Option<String>,
}

/// `tab/open` result. `buffer` is the transcript, when one was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct TabOpenResult {
    pub tab: u64,
    #[serde(default)]
    pub buffer: Option<u64>,
}

/// `ui/input/open` parameters: a text box docked at the bottom of `tab`
/// (Ruvi ADR 0022).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InputOpenParams {
    pub tab: u64,
    pub prompt: String,
    pub placeholder: String,
}

/// `ui/input/open` result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct InputOpenResult {
    pub input: u64,
}

/// `ui/input/submit` notification: the user sent `text` from `input`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct InputSubmitParams {
    pub input: u64,
    pub text: String,
}

/// `ui/input/closed` notification: `input` went away with its tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct InputClosedParams {
    pub input: u64,
}

/// A 0-based buffer position; `col` counts `char`s.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Position {
    pub line: usize,
    pub col: usize,
}

/// `editor/stream/open` parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct StreamOpenParams {
    pub buffer: u64,
    pub at: Position,
}

/// `editor/stream/open` result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct StreamOpenResult {
    pub stream: u64,
}

/// `editor/stream/write` parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StreamWriteParams {
    pub stream: u64,
    pub text: String,
}

/// `editor/stream/close` parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct StreamCloseParams {
    pub stream: u64,
}

/// `editor/diagnostics` parameters: no `buffer`, so every buffer's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct EditorDiagnosticsParams {}
