//! The part of Ruvi's plugin API (protocol version 1) that this plugin uses.
//!
//! Field names and shapes follow Ruvi's `:help plugin-api`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::protocol_home::ViewKey;

/// Plugin protocol version this plugin speaks.
pub const PROTOCOL_VERSION: u32 = 1;

/// JSON-RPC error code for a method nobody implements.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC error code for parameters that do not fit the method.
pub const INVALID_PARAMS: i64 = -32602;

/// JSON-RPC error code when Ruvi refuses a call.
pub const PERMISSION_DENIED: i64 = -32010;

/// The event of Ruvi when a file was written.
pub const BUF_WRITE_POST: &str = "BufWritePost";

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
    pub const TAB_FOCUS: &str = "tab/focus";
    pub const UI_CONFIRM: &str = "ui/confirm";
    pub const CANCEL_REQUEST: &str = "$/cancelRequest";
    pub const UI_INPUT_OPEN: &str = "ui/input/open";
    pub const UI_INPUT_SUBMIT: &str = "ui/input/submit";
    pub const UI_INPUT_CLOSED: &str = "ui/input/closed";
    pub const EDITOR_STATE: &str = "editor/state";
    pub const EDITOR_TEXT: &str = "editor/text";
    pub const EDITOR_DIAGNOSTICS: &str = "editor/diagnostics";
    pub const EDITOR_EVENT: &str = "editor/event";
    pub const EDITOR_OPEN: &str = "editor/open";
    pub const REVIEW_PROPOSE: &str = "review/propose";
    pub const REVIEW_FOCUS: &str = "review/focus";
    /// Plugin → Ruvi request: propose an open review again.
    pub const REVIEW_UPDATE: &str = "review/update";
    pub const REVIEW_RESOLVED: &str = "review/resolved";
    pub const REVIEW_UNDONE: &str = "review/undone";
    pub const UI_FLOW_OPEN: &str = "ui/flow/open";
    pub const UI_FLOW_UPDATE: &str = "ui/flow/update";
    pub const UI_FLOW_FOCUS: &str = "ui/flow/focus";
    pub const UI_FLOW_ACTION: &str = "ui/flow/action";
    pub const UI_FLOW_CLOSED: &str = "ui/flow/closed";
    pub const CHAT_APPEND: &str = "chat/append";
    pub const CHAT_WRITE: &str = "chat/write";
    pub const CHAT_UPDATE: &str = "chat/update";
    pub const CHAT_PENDING: &str = "chat/pending";
    pub const CHAT_OPEN: &str = "chat/open";
    pub const CHAT_PLACE: &str = "chat/place";
    /// Ruvi → plugin: the user wants the chat's card on the map.
    pub const CHAT_MAP: &str = "chat/map";
    pub const UI_PENDING: &str = "ui/pending";
    pub const UI_PENDING_OPEN: &str = "ui/pending/open";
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
    /// Show a chat Ruvi draws from typed blocks (Ruvi ADR 0032).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub chat: bool,
}

/// What a chat block is (Ruvi ADR 0032); Ruvi picks its look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

/// `chat/update` parameters: a block's text replaced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChatUpdateParams {
    pub tab: u64,
    pub block: u64,
    pub text: String,
}

/// `chat/pending` parameters: every block of the chat that waits for the
/// user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChatPendingParams {
    pub tab: u64,
    pub blocks: Vec<u64>,
}

/// `chat/place` parameters: where a chat is on the map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChatPlaceParams {
    pub tab: u64,
    /// The way to it, the outermost first.
    pub trail: Vec<String>,
    /// What the pending list calls the chat.
    pub name: String,
    /// The map of its minimap, as `ui/flow/open` takes one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map: Option<Value>,
}

/// One thing of `ui/pending` that waits for the user outside the open chats.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PendingItem {
    pub id: String,
    pub kind: &'static str,
    pub text: String,
    pub place: String,
}

/// `ui/pending/open` notification: the user chose one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PendingOpenParams {
    pub id: String,
    /// Show its card on the map instead.
    #[serde(default)]
    pub map: bool,
}

/// `chat/map` notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct ChatMapParams {
    pub tab: u64,
}

/// `chat/open` notification: the user opened a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct ChatOpenParams {
    pub tab: u64,
    pub block: u64,
}

/// One answer in a `ui/confirm` dialog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConfirmChoice {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<char>,
}

/// `ui/confirm` parameters: a question in Ruvi's standard choice dialog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmParams {
    pub title: String,
    pub message: String,
    pub choices: Vec<ConfirmChoice>,
    pub cancel_id: Option<String>,
    /// The choice selected at first; without it, the cancel choice or the last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_id: Option<String>,
    /// The block of the plugin's chat that asks, instead of a dialog. Older
    /// Ruvi hosts ignore it and open the dialog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatBlockRef>,
}

/// One block of a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ChatBlockRef {
    pub tab: u64,
    pub block: u64,
}

/// `ui/confirm` result.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ConfirmResult {
    #[serde(default)]
    pub choice: Option<String>,
}

/// `$/cancelRequest` notification parameters: cancels an in-flight request by
/// JSON-RPC id (e.g. an expired `ui/confirm` modal). Older Ruvi hosts ignore
/// unknown notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CancelRequestParams {
    pub id: u64,
}

/// `tab/open` result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct TabOpenResult {
    pub tab: u64,
}

/// `ui/input/open` parameters: a text box docked at the bottom of `tab`
/// (Ruvi ADR 0022).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InputOpenParams {
    pub tab: u64,
    pub prompt: String,
    pub placeholder: String,
    /// The plugin's own keys while the user writes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<ViewKey>,
}

/// `ui/input/open` result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct InputOpenResult {
    pub input: u64,
}

/// `ui/input/submit` notification: the user sent `text` from `input`, as a
/// reply to the chat's `marked` blocks.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct InputSubmitParams {
    pub input: u64,
    pub text: String,
    #[serde(default)]
    pub marked: Vec<u64>,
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

/// `editor/diagnostics` parameters: no `buffer`, so every buffer's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct EditorDiagnosticsParams {}
