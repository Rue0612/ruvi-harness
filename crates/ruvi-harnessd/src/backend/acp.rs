//! Native Agent Client Protocol (ACP) adapter built on
//! [`super::acp_wire`] types and [`StdioJsonRpc`].
//!
//! All incoming agent strings, tool updates, and permission requests are treated
//! as untrusted (`session/request_permission` goes to the caller's permission
//! ask and otherwise fails closed with `Cancelled` on
//! headless/unapproved tool requests; real OS confinement lives in Zone A/C).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::acp_wire::{
    AGENT_METHOD_NAMES, CLIENT_METHOD_NAMES, CancelNotification, ClientCapabilities, ContentBlock,
    Implementation, InitializeRequest, InitializeResponse, McpServer, McpServerStdio,
    NewSessionRequest, NewSessionResponse, PermissionOptionKind, PromptRequest as AcpPromptRequest,
    PromptResponse, ProtocolVersion, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome, SessionId, SessionNotification,
    SessionUpdate,
};
use ruvi_harness_sandbox::ExecutionMode;
use serde_json::Value;

use super::acp_cost::RunningCost;
use super::permission::{PermissionAsk, PermissionDecision, PermissionRequest};
use super::stdio::{DEFAULT_RPC_TIMEOUT, RpcWriter, StdioJsonRpc};
use super::{
    AgentBackend, AgentEvent, BackendCapabilities, BackendError, BackendKind, CancelHandle,
    DEFAULT_TURN_TIMEOUT, PromptRequest, QuotaExhaustedEvent, SessionHandle, SessionOpenRequest,
    TurnHooks, TurnReport,
};

/// Native ACP JSON-RPC error code conventionally used or custom rate-limit code.
const RPC_METHOD_NOT_FOUND: i64 = -32601;
const RPC_RATE_LIMITED: i64 = -32029;
const HTTP_TOO_MANY_REQUESTS: u16 = 429;

/// Client adapter speaking standard ACP v1 over stdio JSON-RPC 2.0.
pub struct AcpBackend {
    provider_id: String,
    command: Command,
    timeout: Duration,
    turn_timeout: Duration,
    stderr_log: Option<PathBuf>,
    transport: Option<StdioJsonRpc>,
    pending_contexts: BTreeMap<String, String>,
    costs: BTreeMap<String, RunningCost>,
}

impl AcpBackend {
    /// Configures an ACP backend launching `program` with `args`.
    #[must_use]
    pub fn new(
        provider_id: impl Into<String>,
        program: impl AsRef<Path>,
        args: Vec<OsString>,
    ) -> Self {
        let mut command = Command::new(program.as_ref());
        command.args(args);
        Self::from_command(provider_id, command)
    }

    /// Configures a backend launched by a ready `command`, such as the Zone A
    /// `bwrap` command from `ZoneLauncher::zone_a_command`.
    #[must_use]
    pub fn from_command(provider_id: impl Into<String>, command: Command) -> Self {
        Self {
            provider_id: provider_id.into(),
            command,
            timeout: DEFAULT_RPC_TIMEOUT,
            turn_timeout: DEFAULT_TURN_TIMEOUT,
            stderr_log: None,
            transport: None,
            pending_contexts: BTreeMap::new(),
            costs: BTreeMap::new(),
        }
    }

    /// Appends environment variables passed to the ACP subprocess.
    #[must_use]
    pub fn with_env(mut self, envs: Vec<(OsString, OsString)>) -> Self {
        self.command.envs(envs);
        self
    }

    /// Overrides the per-RPC wall-clock timeout.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Appends the backend's stderr to `path` instead of discarding it.
    #[must_use]
    pub fn with_stderr_log(mut self, path: PathBuf) -> Self {
        self.stderr_log = Some(path);
        self
    }

    /// Overrides the wall-clock limit of one prompt turn.
    #[must_use]
    pub const fn with_turn_timeout(mut self, timeout: Duration) -> Self {
        self.turn_timeout = timeout;
        self
    }

    fn ensure_transport(&mut self) -> Result<&mut StdioJsonRpc, BackendError> {
        if self.transport.is_none() {
            let stderr = match &self.stderr_log {
                Some(path) => Stdio::from(super::open_private_log(path)?),
                None => Stdio::null(),
            };
            self.transport = Some(StdioJsonRpc::spawn_with_stderr(
                &mut self.command,
                self.timeout,
                stderr,
            )?);
        }
        self.transport.as_mut().ok_or(BackendError::TransportClosed)
    }
}

impl AgentBackend for AcpBackend {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn initialize(&mut self) -> Result<BackendCapabilities, BackendError> {
        let req = InitializeRequest {
            protocol_version: ProtocolVersion::V1,
            client_capabilities: ClientCapabilities::default(),
            client_info: Some(Implementation::new(
                "ruvi-harnessd",
                env!("CARGO_PKG_VERSION"),
            )),
        };
        let params = serde_json::to_value(req)?;
        let raw = self.ensure_transport()?.call_with_handler(
            AGENT_METHOD_NAMES.initialize,
            &params,
            reject_unexpected_incoming,
        )?;
        let resp: InitializeResponse = serde_json::from_value(raw)?;
        let _ = resp.agent_capabilities;
        Ok(BackendCapabilities {
            provider_id: self.provider_id.clone(),
            kind: BackendKind::Acp,
            models: Vec::new(),
            supports_fork: false,
            supports_rollback: false,
            supports_quota_signals: true,
        })
    }

    fn open_session(&mut self, req: &SessionOpenRequest) -> Result<SessionHandle, BackendError> {
        let params = new_session_params(req)?;
        let raw = self.ensure_transport()?.call_with_handler(
            AGENT_METHOD_NAMES.session_new,
            &params,
            reject_unexpected_incoming,
        )?;
        let resp: NewSessionResponse = serde_json::from_value(raw)?;
        let session_id = resp.session_id.0.clone();
        if let Some(ctx) = &req.capsule_context {
            self.pending_contexts
                .insert(session_id.clone(), ctx.clone());
        }
        Ok(SessionHandle {
            provider_id: self.provider_id.clone(),
            session_id,
        })
    }

    fn send_prompt_hooked(
        &mut self,
        req: &PromptRequest,
        hooks: &mut dyn TurnHooks,
    ) -> Result<TurnReport, BackendError> {
        let mut full_prompt = String::new();
        // Informational context only; Plan-mode read-only enforcement lives in
        // schema omission (`filter_tools_for_mode`), fail-closed
        // `session/request_permission` denial, and Zone A/C OS confinement.
        if req.mode == ExecutionMode::Plan {
            full_prompt.push_str("[Mode: READ-ONLY PLAN]\n");
        }
        if let Some(ctx) = self.pending_contexts.remove(&req.session_id) {
            full_prompt.push_str(&ctx);
            full_prompt.push('\n');
        }
        full_prompt.push_str(&req.prompt);

        let acp_req = AcpPromptRequest {
            session_id: SessionId::new(req.session_id.as_str()),
            prompt: vec![ContentBlock::from(full_prompt)],
        };
        let params = serde_json::to_value(acp_req)?;
        let mut events = Vec::new();
        let turn_timeout = self.turn_timeout;
        let mut cost = self.costs.remove(&req.session_id).unwrap_or_default();
        let outcome = self.ensure_transport()?.call_with_timeout(
            AGENT_METHOD_NAMES.session_prompt,
            &params,
            turn_timeout,
            |writer, msg| handle_prompt_incoming(writer, msg, &mut events, &mut cost, hooks),
        );
        self.costs.insert(req.session_id.clone(), cost);

        match outcome {
            Ok(raw) => {
                let resp: PromptResponse = serde_json::from_value(raw)?;
                let stop_reason = serde_json::to_value(resp.stop_reason)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "end_turn".to_owned());
                events.push(AgentEvent::Completed {
                    stop_reason: stop_reason.clone(),
                });
                Ok(TurnReport {
                    session_id: req.session_id.clone(),
                    events,
                    quota_exhausted: None,
                    stop_reason: Some(stop_reason),
                })
            }
            Err(BackendError::RpcError { code, message }) if is_quota_rpc_error(code, &message) => {
                let http_status =
                    message_mentions_429(code, &message).then_some(HTTP_TOO_MANY_REQUESTS);
                let quota = QuotaExhaustedEvent {
                    provider_id: self.provider_id.clone(),
                    reason: message,
                    retry_after_secs: None,
                    http_status,
                    recoverable: true,
                };
                let event = AgentEvent::QuotaExhausted(quota.clone());
                hooks.event(&event);
                events.push(event);
                Ok(TurnReport {
                    session_id: req.session_id.clone(),
                    events,
                    quota_exhausted: Some(quota),
                    stop_reason: Some("quota_exhausted".to_owned()),
                })
            }
            Err(err) => Err(err),
        }
    }

    fn cancel_handle(&mut self, session_id: &str) -> Result<CancelHandle, BackendError> {
        let note = CancelNotification {
            session_id: SessionId::new(session_id),
        };
        let transport = self.ensure_transport()?;
        Ok(CancelHandle {
            params: serde_json::to_value(note)?,
            writer: transport.writer(),
            process: transport.process(),
            method: AGENT_METHOD_NAMES.session_cancel,
        })
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        if let Some(mut transport) = self.transport.take() {
            transport.shutdown()?;
        }
        Ok(())
    }
}

/// `session/new` parameters: the worktree and the daemon's MCP servers, each
/// as a stdio server (the only transport every ACP v1 agent supports).
pub(crate) fn new_session_params(req: &SessionOpenRequest) -> Result<Value, BackendError> {
    let mcp_servers = req
        .mcp_servers
        .iter()
        .map(|server| {
            McpServer::Stdio(McpServerStdio {
                name: server.name.clone(),
                command: server.command.clone(),
                args: server.args.clone(),
                env: Vec::new(),
            })
        })
        .collect();
    Ok(serde_json::to_value(NewSessionRequest {
        cwd: req.cwd.clone(),
        mcp_servers,
    })?)
}

fn reject_unexpected_incoming(writer: &mut RpcWriter, msg: &Value) -> Result<(), BackendError> {
    if let (Some(id), Some(_method)) = (msg.get("id"), msg.get("method")) {
        writer.send_error(id, RPC_METHOD_NOT_FOUND, "method not handled during setup")?;
    }
    Ok(())
}

fn handle_prompt_incoming(
    writer: &mut RpcWriter,
    msg: &Value,
    events: &mut Vec<AgentEvent>,
    cost: &mut RunningCost,
    hooks: &mut dyn TurnHooks,
) -> Result<(), BackendError> {
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        return Ok(());
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    if let Some(id) = msg.get("id") {
        if method == CLIENT_METHOD_NAMES.session_request_permission {
            let mut ask = |request: &PermissionRequest| hooks.permission(request);
            let reply = RequestPermissionResponse {
                outcome: permission_outcome(params, &mut ask),
            };
            writer.send_response(id, &serde_json::to_value(reply)?)?;
        } else {
            writer.send_error(id, RPC_METHOD_NOT_FOUND, &format!("unsupported `{method}`"))?;
        }
        return Ok(());
    }

    if method == CLIENT_METHOD_NAMES.session_update
        && let Ok(note) = serde_json::from_value::<SessionNotification>(params)
    {
        // An update without a title only repeats a call id: nothing to show live.
        let untitled = matches!(
            &note.update,
            SessionUpdate::ToolCallUpdate(update) if update.fields.title.is_none()
        );
        let event = match note.update {
            SessionUpdate::UsageUpdate(update) => {
                update.cost.and_then(|total| cost.usage_event(&total))
            }
            other => map_session_update(other),
        };
        if let Some(event) = event {
            if !untitled {
                hooks.event(&event);
            }
            events.push(event);
        }
    }
    Ok(())
}

fn map_session_update(update: SessionUpdate) -> Option<AgentEvent> {
    match update {
        SessionUpdate::AgentMessageChunk(chunk) => match chunk.content {
            ContentBlock::Text(text) => Some(AgentEvent::TextDelta { text: text.text }),
            ContentBlock::Other => None,
        },
        SessionUpdate::ToolCall(tc) => {
            let tool = tc.name.unwrap_or_else(|| tc.title.clone());
            Some(AgentEvent::ToolCall {
                tool,
                summary: tc.title,
            })
        }
        SessionUpdate::ToolCallUpdate(tu) => {
            let summary = tu.fields.title.unwrap_or_else(|| tu.tool_call_id.0.clone());
            Some(AgentEvent::ToolCall {
                tool: tu.tool_call_id.0.clone(),
                summary,
            })
        }
        SessionUpdate::UsageUpdate(_) | SessionUpdate::Other => None,
    }
}

fn is_quota_rpc_error(code: i64, message: &str) -> bool {
    if message_mentions_429(code, message) {
        return true;
    }
    let lower = message.to_ascii_lowercase();
    ["rate limit", "rate_limit", "quota", "too many requests"]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn message_mentions_429(code: i64, msg: &str) -> bool {
    code == i64::from(HTTP_TOO_MANY_REQUESTS) || code == RPC_RATE_LIMITED || msg.contains("429")
}

/// Asks `ask` about an ACP permission request. Allowing picks the agent's
/// "allow once" option and never "allow always"; refusing picks "reject once".
/// Without such an option, or when the request does not parse, the answer is
/// `Cancelled`, which refuses.
fn permission_outcome(params: Value, ask: &mut PermissionAsk<'_>) -> RequestPermissionOutcome {
    let Ok(req) = serde_json::from_value::<RequestPermissionRequest>(params) else {
        return RequestPermissionOutcome::Cancelled;
    };
    let fields = &req.tool_call.fields;
    let tool = fields
        .kind
        .as_ref()
        .and_then(|kind| serde_json::to_value(kind).ok())
        .and_then(|kind| kind.as_str().map(str::to_owned))
        .unwrap_or_else(|| req.tool_call.tool_call_id.0.clone());
    let request = PermissionRequest {
        tool,
        summary: fields.title.clone().unwrap_or_default(),
        input: fields.raw_input.clone().unwrap_or(Value::Null),
    };
    let wanted = match ask(&request) {
        PermissionDecision::Allow => PermissionOptionKind::AllowOnce,
        PermissionDecision::Deny | PermissionDecision::TooLong => PermissionOptionKind::RejectOnce,
    };
    req.options
        .iter()
        .find(|option| option.kind == wanted)
        .map_or(RequestPermissionOutcome::Cancelled, |option| {
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome {
                option_id: option.option_id.clone(),
            })
        })
}

#[cfg(test)]
#[path = "acp_session_tests.rs"]
mod session_tests;
