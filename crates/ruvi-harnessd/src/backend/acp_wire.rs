//! Minimal ACP v1 JSON-RPC wire types used by [`super::acp`].
//!
//! Replaces `agent-client-protocol-schema` (~12k lines + 74 transitive crates)
//! with only the types exchanged over stdio by this daemon.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// ACP protocol version identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProtocolVersion(pub u16);

impl ProtocolVersion {
    /// ACP protocol version 1.
    pub const V1: Self = Self(1);
}

/// Method names handled by an ACP agent.
pub struct AgentMethodNames {
    /// Handshake method.
    pub initialize: &'static str,
    /// Create a new session.
    pub session_new: &'static str,
    /// Send a prompt turn.
    pub session_prompt: &'static str,
    /// Cancel a running prompt turn.
    pub session_cancel: &'static str,
}

/// Standard ACP v1 agent method names.
pub const AGENT_METHOD_NAMES: AgentMethodNames = AgentMethodNames {
    initialize: "initialize",
    session_new: "session/new",
    session_prompt: "session/prompt",
    session_cancel: "session/cancel",
};

/// Method names handled by an ACP client.
pub struct ClientMethodNames {
    /// Streaming session update notification.
    pub session_update: &'static str,
    /// Tool permission request from the agent.
    pub session_request_permission: &'static str,
}

/// Standard ACP v1 client method names.
pub const CLIENT_METHOD_NAMES: ClientMethodNames = ClientMethodNames {
    session_update: "session/update",
    session_request_permission: "session/request_permission",
};

/// Opaque session identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(pub String);

impl SessionId {
    /// Wraps a session identifier string.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// Opaque tool call identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolCallId(pub String);

impl ToolCallId {
    /// Wraps a tool call identifier string.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// Opaque permission option identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PermissionOptionId(pub String);

/// Empty client capability advertisement.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientCapabilities {}

/// Empty agent capability advertisement.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCapabilities {}

/// Client or agent name and version metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Implementation {
    /// Program name.
    pub name: String,
    /// Program version.
    pub version: String,
}

impl Implementation {
    /// Creates implementation metadata.
    #[must_use]
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
        }
    }
}

/// `initialize` request parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeRequest {
    /// Latest protocol version supported by the client.
    pub protocol_version: ProtocolVersion,
    /// Capabilities supported by the client.
    #[serde(default)]
    pub client_capabilities: ClientCapabilities,
    /// Client name and version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_info: Option<Implementation>,
}

/// `initialize` response payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    /// Negotiated protocol version.
    pub protocol_version: ProtocolVersion,
    /// Capabilities supported by the agent.
    #[serde(default)]
    pub agent_capabilities: AgentCapabilities,
    /// Agent name and version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_info: Option<Implementation>,
}

/// Environment variable pair for a stdio MCP server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVariable {
    /// Variable name.
    pub name: String,
    /// Variable value.
    pub value: String,
}

/// Stdio MCP server configuration sent in `session/new`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerStdio {
    /// Human-readable server name.
    pub name: String,
    /// Executable path.
    pub command: PathBuf,
    /// Command-line arguments.
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables (always serialized as an array for ACP v1).
    #[serde(default)]
    pub env: Vec<EnvVariable>,
}

/// MCP server transport enum; `Stdio` is untagged per ACP v1 wire format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpServer {
    /// Stdio transport (no `"type"` tag on the wire).
    #[serde(untagged)]
    Stdio(McpServerStdio),
}

/// `session/new` request parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionRequest {
    /// Working directory for the session.
    pub cwd: PathBuf,
    /// MCP servers attached to the session.
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
}

/// `session/new` response payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionResponse {
    /// Created session identifier.
    pub session_id: SessionId,
}

/// Plain text content payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextContent {
    /// Text string.
    pub text: String,
}

/// Tagged content block in prompts and streamed chunks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// Plain text block.
    Text(TextContent),
    /// Any other content block kind ignored by this client.
    #[serde(other)]
    Other,
}

impl From<String> for ContentBlock {
    fn from(text: String) -> Self {
        Self::Text(TextContent { text })
    }
}

impl From<&str> for ContentBlock {
    fn from(text: &str) -> Self {
        Self::Text(TextContent {
            text: text.to_owned(),
        })
    }
}

/// Content chunk wrapper for streamed message notifications.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentChunk {
    /// Block carried by this chunk.
    pub content: ContentBlock,
}

/// `session/prompt` request parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRequest {
    /// Session receiving the prompt.
    pub session_id: SessionId,
    /// Prompt content blocks.
    pub prompt: Vec<ContentBlock>,
}

/// Why a prompt turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// Turn completed normally.
    EndTurn,
    /// Token limit reached.
    MaxTokens,
    /// Request limit reached.
    MaxTurnRequests,
    /// Agent refused to continue.
    Refusal,
    /// Turn cancelled by client.
    Cancelled,
}

/// `session/prompt` response payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResponse {
    /// Reason the turn stopped.
    pub stop_reason: StopReason,
}

/// `session/cancel` notification parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelNotification {
    /// Session to cancel.
    pub session_id: SessionId,
}

/// Cumulative session cost reported by an agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    /// Cumulative cost amount.
    pub amount: f64,
    /// Currency code (e.g. `"USD"`).
    pub currency: String,
}

impl Cost {
    /// Creates a cumulative cost record.
    #[must_use]
    pub fn new(amount: f64, currency: impl Into<String>) -> Self {
        Self {
            amount,
            currency: currency.into(),
        }
    }
}

/// Context window and cost update notification payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageUpdate {
    /// Tokens currently in context.
    pub used: u64,
    /// Total context window size.
    pub size: u64,
    /// Optional cumulative session cost.
    #[serde(default)]
    pub cost: Option<Cost>,
}

/// New tool call notification payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    /// Unique tool call identifier within the session.
    pub tool_call_id: ToolCallId,
    /// Human-readable title.
    pub title: String,
    /// Optional programmatic tool name.
    #[serde(default)]
    pub name: Option<String>,
}

/// Partial fields carried by [`ToolCallUpdate`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallUpdateFields {
    /// Optional tool kind string.
    #[serde(default)]
    pub kind: Option<String>,
    /// Optional updated title.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional raw tool input value.
    #[serde(default)]
    pub raw_input: Option<Value>,
}

/// Update to an existing tool call or detail inside a permission request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallUpdate {
    /// Identifier of the tool call being updated.
    pub tool_call_id: ToolCallId,
    /// Flattened partial fields.
    #[serde(flatten)]
    pub fields: ToolCallUpdateFields,
}

/// Tagged update payload inside [`SessionNotification`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
pub enum SessionUpdate {
    /// Streamed chunk of agent message text.
    AgentMessageChunk(ContentChunk),
    /// Newly initiated tool call.
    ToolCall(ToolCall),
    /// Update to an existing tool call.
    ToolCallUpdate(ToolCallUpdate),
    /// Context and cumulative cost update.
    UsageUpdate(UsageUpdate),
    /// Any other session update ignored by this client.
    #[serde(other)]
    Other,
}

/// `session/update` notification parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotification {
    /// Session identifier.
    pub session_id: SessionId,
    /// Update payload.
    pub update: SessionUpdate,
}

/// Semantic kind of a permission option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOptionKind {
    /// Allow this single operation.
    AllowOnce,
    /// Allow this operation and remember.
    AllowAlways,
    /// Reject this single operation.
    RejectOnce,
    /// Reject this operation and remember.
    RejectAlways,
}

/// Single choice offered by `session/request_permission`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    /// Identifier returned if selected.
    pub option_id: PermissionOptionId,
    /// Human-readable option label.
    pub name: String,
    /// Semantic kind of this option.
    pub kind: PermissionOptionKind,
}

/// `session/request_permission` request parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionRequest {
    /// Session identifier.
    pub session_id: SessionId,
    /// Tool call requesting permission.
    pub tool_call: ToolCallUpdate,
    /// Choices offered by the agent.
    pub options: Vec<PermissionOption>,
}

/// User's selected option payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectedPermissionOutcome {
    /// Selected option identifier.
    pub option_id: PermissionOptionId,
}

/// Outcome of a `session/request_permission` request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RequestPermissionOutcome {
    /// Cancelled or refused without selecting an option.
    Cancelled,
    /// One of the offered options was selected.
    Selected(SelectedPermissionOutcome),
}

/// `session/request_permission` response payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionResponse {
    /// Chosen permission outcome.
    pub outcome: RequestPermissionOutcome,
}
