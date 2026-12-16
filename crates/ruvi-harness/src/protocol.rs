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
    /// The `config` table of the plugin's `[plugins.<name>]` entry.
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
