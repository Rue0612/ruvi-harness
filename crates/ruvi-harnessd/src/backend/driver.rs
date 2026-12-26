//! Out-of-tree `ruvi-harness-driver` stdio JSON-RPC 2.0 client (Ruvi ADR 0012).
//!
//! Used for thin external provider drivers (`ruvi-antigravity`, `ruvi-claude`,
//! `ruvi-opencode`, and community drivers in any language) exposing richer
//! metadata than base ACP: model catalogs, quota/rate-limit events, and fast
//! session forking.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission::{
    LATER_MESSAGE, PermissionAsk, PermissionDecision, PermissionRequest, TOO_LONG_MESSAGE,
};
use super::stdio::{DEFAULT_RPC_TIMEOUT, RpcWriter, StdioJsonRpc};
use super::{
    AgentBackend, AgentEvent, BackendCapabilities, BackendError, BackendKind, CancelHandle,
    DEFAULT_TURN_TIMEOUT, ModelDescriptor, PromptRequest, QuotaExhaustedEvent, SessionHandle,
    SessionOpenRequest, TurnHooks, TurnReport,
};

/// Wire protocol version spoken with external `ruvi-harness-driver` binaries.
pub const DRIVER_PROTOCOL_VERSION: u32 = 1;
const RPC_METHOD_NOT_FOUND: i64 = -32601;

/// JSON-RPC method names defined by the `ruvi-harness-driver` v1 protocol.
pub mod methods {
    /// Initialize driver and return capabilities/model catalog.
    pub const INITIALIZE: &str = "driver/initialize";
    /// Open or resume a driver session inside an isolated worktree. Params
    /// are [`super::super::SessionOpenRequest`] in `camelCase`. The optional
    /// `mcp_servers`, the one name in `snake_case`, lists daemon-generated
    /// stdio MCP servers (omitted when empty) as `{"args": [..], "command": "/abs/path", "name": ".."}`,
    /// which the driver passes to its agent (e.g. Claude Code
    /// `--mcp-config`) and never merges with repository MCP config.
    pub const SESSION_OPEN: &str = "driver/session_open";
    /// Execute a prompt turn while streaming `driver/event` notifications.
    pub const PROMPT: &str = "driver/prompt";
    /// Cancel an active prompt turn.
    pub const CANCEL: &str = "driver/cancel";
    /// Fork an existing driver session handle.
    pub const FORK: &str = "driver/fork";
    /// Gracefully shut down the driver process.
    pub const SHUTDOWN: &str = "driver/shutdown";
    /// Streaming notification emitted by a driver during `driver/prompt`.
    pub const EVENT: &str = "driver/event";
    /// Request from the driver: may the agent run this tool (harness ADR
    /// `0004`)?
    pub const REQUEST_PERMISSION: &str = "driver/request_permission";
}

/// `decision` value that lets a tool run.
const DECISION_ALLOW: &str = "allow";
/// `decision` value that refuses a tool.
const DECISION_DENY: &str = "deny";
/// Message sent with a refusal.
const DENY_MESSAGE: &str = "denied in Ruvi";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriverInitResult {
    protocol_version: u32,
    #[serde(default)]
    models: Vec<ModelDescriptor>,
    #[serde(default)]
    supports_fork: bool,
    #[serde(default)]
    supports_rollback: bool,
    #[serde(default)]
    supports_quota_signals: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriverSessionResult {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriverPromptResult {
    #[serde(default)]
    stop_reason: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DriverPromptParams<'a> {
    session_id: &'a str,
    prompt: &'a str,
    #[serde(with = "super::execution_mode_serde")]
    mode: ruvi_harness_sandbox::ExecutionMode,
}

/// Client adapter speaking `ruvi-harness-driver` v1 over [`StdioJsonRpc`].
pub struct DriverBackend {
    provider_id: String,
    command: Command,
    timeout: Duration,
    turn_timeout: Duration,
    stderr_log: Option<PathBuf>,
    transport: Option<StdioJsonRpc>,
}

impl DriverBackend {
    /// Configures an external driver backend launching `program` with `args`.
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
        }
    }

    /// Appends environment variables passed to the driver subprocess.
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

    /// Requests the driver to fork `session_id` into a new handle for parallel
    /// exploration or A/B comparison.
    pub fn fork_session(
        &mut self,
        session_id: &str,
        label: Option<&str>,
    ) -> Result<SessionHandle, BackendError> {
        let params = json!({
            "sessionId": session_id,
            "label": label,
        });
        let raw = self.ensure_transport()?.call_with_handler(
            methods::FORK,
            &params,
            reject_unexpected_incoming,
        )?;
        let res: DriverSessionResult = serde_json::from_value(raw)?;
        Ok(SessionHandle {
            provider_id: self.provider_id.clone(),
            session_id: res.session_id,
        })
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

impl AgentBackend for DriverBackend {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn initialize(&mut self) -> Result<BackendCapabilities, BackendError> {
        let params = json!({ "protocolVersion": DRIVER_PROTOCOL_VERSION });
        let raw = self.ensure_transport()?.call_with_handler(
            methods::INITIALIZE,
            &params,
            reject_unexpected_incoming,
        )?;
        let parsed: DriverInitResult = serde_json::from_value(raw)?;
        if parsed.protocol_version != DRIVER_PROTOCOL_VERSION {
            return Err(BackendError::Protocol(format!(
                "driver protocol version {} (expected {DRIVER_PROTOCOL_VERSION})",
                parsed.protocol_version
            )));
        }
        Ok(BackendCapabilities {
            provider_id: self.provider_id.clone(),
            kind: BackendKind::Driver,
            models: parsed.models,
            supports_fork: parsed.supports_fork,
            supports_rollback: parsed.supports_rollback,
            supports_quota_signals: parsed.supports_quota_signals,
        })
    }

    fn open_session(&mut self, req: &SessionOpenRequest) -> Result<SessionHandle, BackendError> {
        let params = serde_json::to_value(req)?;
        let raw = self.ensure_transport()?.call_with_handler(
            methods::SESSION_OPEN,
            &params,
            reject_unexpected_incoming,
        )?;
        let res: DriverSessionResult = serde_json::from_value(raw)?;
        Ok(SessionHandle {
            provider_id: self.provider_id.clone(),
            session_id: res.session_id,
        })
    }

    fn send_prompt_hooked(
        &mut self,
        req: &PromptRequest,
        hooks: &mut dyn TurnHooks,
    ) -> Result<TurnReport, BackendError> {
        let params = serde_json::to_value(DriverPromptParams {
            session_id: &req.session_id,
            prompt: &req.prompt,
            mode: req.mode,
        })?;
        let mut events = Vec::new();
        let mut quota_exhausted: Option<QuotaExhaustedEvent> = None;
        let turn_timeout = self.turn_timeout;
        let raw = self.ensure_transport()?.call_with_timeout(
            methods::PROMPT,
            &params,
            turn_timeout,
            |writer, msg| {
                if let (Some(id), Some(method)) = (msg.get("id"), msg.get("method")) {
                    if method.as_str() == Some(methods::REQUEST_PERMISSION) {
                        let mut ask = |request: &PermissionRequest| hooks.permission(request);
                        writer.send_response(id, &permission_answer(msg, &mut ask))?;
                    } else {
                        writer.send_error(id, RPC_METHOD_NOT_FOUND, "method not handled")?;
                    }
                    return Ok(());
                }
                if msg.get("method").and_then(Value::as_str) == Some(methods::EVENT)
                    && let Some(param_val) = msg.get("params")
                    && let Ok(event) = serde_json::from_value::<AgentEvent>(param_val.clone())
                {
                    if let AgentEvent::QuotaExhausted(ref ev) = event {
                        quota_exhausted = Some(ev.clone());
                    }
                    hooks.event(&event);
                    events.push(event);
                }
                Ok(())
            },
        )?;
        let parsed: DriverPromptResult = serde_json::from_value(raw)?;
        Ok(TurnReport {
            session_id: req.session_id.clone(),
            events,
            quota_exhausted,
            stop_reason: parsed.stop_reason,
        })
    }

    fn cancel_handle(&mut self, session_id: &str) -> Result<CancelHandle, BackendError> {
        let transport = self.ensure_transport()?;
        Ok(CancelHandle {
            writer: transport.writer(),
            process: transport.process(),
            method: methods::CANCEL,
            params: json!({ "sessionId": session_id }),
        })
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        if let Some(mut transport) = self.transport.take() {
            let _ = transport.send_notification(methods::SHUTDOWN, &Value::Null);
            transport.shutdown()?;
        }
        Ok(())
    }
}

fn reject_unexpected_incoming(writer: &mut RpcWriter, msg: &Value) -> Result<(), BackendError> {
    if let (Some(id), Some(_method)) = (msg.get("id"), msg.get("method")) {
        writer.send_error(id, RPC_METHOD_NOT_FOUND, "method not handled")?;
    }
    Ok(())
}

/// Answers `driver/request_permission`; a request that does not parse is
/// refused without asking.
fn permission_answer(msg: &Value, ask: &mut PermissionAsk<'_>) -> Value {
    let request = msg
        .get("params")
        .cloned()
        .and_then(|params| serde_json::from_value::<PermissionRequest>(params).ok());
    match request.map(|req| ask(&req)) {
        Some(PermissionDecision::Allow) => json!({ "decision": DECISION_ALLOW }),
        Some(PermissionDecision::TooLong) => {
            json!({ "decision": DECISION_DENY, "message": TOO_LONG_MESSAGE })
        }
        Some(PermissionDecision::Later) => {
            json!({ "decision": DECISION_DENY, "message": LATER_MESSAGE })
        }
        Some(PermissionDecision::Deny) | None => {
            json!({ "decision": DECISION_DENY, "message": DENY_MESSAGE })
        }
    }
}
