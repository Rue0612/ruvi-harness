//! Out-of-tree `ruvi-harness-driver` stdio JSON-RPC 2.0 client (Ruvi ADR 0012).
//!
//! Used for thin external provider drivers (`ruvi-antigravity`, `ruvi-claude`,
//! `ruvi-opencode`, and community drivers in any language) exposing richer
//! metadata than base ACP: model catalogs, quota/rate-limit events, and fast
//! session forking.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ruvi_harness_sandbox::Launch;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::permission::{
    LATER_MESSAGE, PermissionAsk, PermissionDecision, PermissionRequest, TOO_LONG_MESSAGE,
};
use super::plan_usage::{PlanUsage, PlanUsageAnswer};
use super::transport::{BackendTransport, RPC_METHOD_NOT_FOUND, reject_unexpected_incoming};
use super::{
    AgentBackend, AgentEvent, BackendCapabilities, BackendError, BackendKind, CancelHandle,
    ModelDescriptor, PromptRequest, QuotaExhaustedEvent, SessionHandle, SessionOpenRequest,
    TurnHooks, TurnReport,
};
use crate::turn_waits::TurnWaits;

/// Wire protocol version spoken with external `ruvi-harness-driver` binaries.
pub const DRIVER_PROTOCOL_VERSION: u32 = 1;

/// Error code of a `driver/prompt` whose provider takes no login the agent
/// has: the user must sign in (harness ADR `0060`).
pub const NOT_SIGNED_IN: i64 = -32002;
/// Error code of a `driver/prompt` whose session the provider no longer has.
/// Only when nothing of the prompt reached the model, so the same one can be
/// sent in a new session (decision `0138`).
pub const CONVERSATION_LOST: i64 = -32003;

/// JSON-RPC method names defined by the `ruvi-harness-driver` v1 protocol.
pub mod methods {
    /// Initialize driver and return capabilities/model catalog.
    pub const INITIALIZE: &str = "driver/initialize";
    /// Open or resume a driver session inside an isolated worktree. Params
    /// are [`super::super::SessionOpenRequest`] in `camelCase`. The optional
    /// `mcp_servers`, the one name in `snake_case`, lists daemon-generated
    /// stdio MCP servers (omitted when empty) as `{"args": [..], "command": "/abs/path", "name": "..", "non_edit_tools": [..]}`,
    /// where `non_edit_tools` is omitted when empty, which the driver passes
    /// to its agent (e.g. Claude Code `--mcp-config`) and never merges with
    /// repository MCP config.
    pub const SESSION_OPEN: &str = "driver/session_open";
    /// Execute a prompt turn while streaming `driver/event` notifications.
    pub const PROMPT: &str = "driver/prompt";
    /// Cancel an active prompt turn.
    pub const CANCEL: &str = "driver/cancel";
    /// How much of the user's plan is used, from a driver whose `initialize`
    /// says `supportsPlanUsage`. It runs no turn and spends no tokens.
    pub const PLAN_USAGE: &str = "driver/plan_usage";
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
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per optional feature of the driver protocol"
)]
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
    #[serde(default)]
    supports_images: bool,
    #[serde(default)]
    supports_plan_usage: bool,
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
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    images: &'a [std::path::PathBuf],
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    extra_usage: bool,
}

/// Client adapter speaking `ruvi-harness-driver` v1 over [`super::stdio::StdioJsonRpc`].
pub struct DriverBackend {
    transport: BackendTransport,
    /// Whether the driver said that it tells the plan's usage.
    tells_plan_usage: bool,
}

impl DriverBackend {
    /// Configures a backend that talks to `program`: an agent's sandbox.
    #[must_use]
    pub fn new(provider_id: impl Into<String>, program: impl Launch + Send + 'static) -> Self {
        Self {
            transport: BackendTransport::new(provider_id, program),
            tells_plan_usage: false,
        }
    }

    /// Overrides the per-RPC wall-clock timeout.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.transport.timeout = timeout;
        self
    }

    /// Appends the backend's stderr to `path` instead of discarding it.
    #[must_use]
    pub fn with_stderr_log(mut self, path: PathBuf) -> Self {
        self.transport = self.transport.with_stderr_log(path);
        self
    }

    /// Overrides the wall-clock limit of one prompt turn.
    #[must_use]
    pub const fn with_turn_timeout(mut self, timeout: Duration) -> Self {
        self.transport.turn_timeout = timeout;
        self
    }

    /// The time that commands of the agent wait for their turn is not counted.
    #[must_use]
    pub(crate) fn with_turn_waits(mut self, waits: Arc<TurnWaits>) -> Self {
        self.transport.turn_waits = waits;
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
        let raw = self.transport.ensure_transport()?.call_with_handler(
            methods::FORK,
            &params,
            |writer, msg| reject_unexpected_incoming(writer, msg, "method not handled"),
        )?;
        let res: DriverSessionResult = serde_json::from_value(raw)?;
        Ok(SessionHandle {
            provider_id: self.provider_id().to_owned(),
            session_id: res.session_id,
        })
    }
}

impl AgentBackend for DriverBackend {
    fn provider_id(&self) -> &str {
        self.transport.provider_id()
    }

    fn initialize(&mut self) -> Result<BackendCapabilities, BackendError> {
        let params = json!({ "protocolVersion": DRIVER_PROTOCOL_VERSION });
        let raw = self.transport.ensure_transport()?.call_with_handler(
            methods::INITIALIZE,
            &params,
            |writer, msg| reject_unexpected_incoming(writer, msg, "method not handled"),
        )?;
        let parsed: DriverInitResult = serde_json::from_value(raw)?;
        if parsed.protocol_version != DRIVER_PROTOCOL_VERSION {
            return Err(BackendError::Protocol(format!(
                "driver protocol version {} (expected {DRIVER_PROTOCOL_VERSION})",
                parsed.protocol_version
            )));
        }
        self.tells_plan_usage = parsed.supports_plan_usage;
        Ok(BackendCapabilities {
            provider_id: self.provider_id().to_owned(),
            kind: BackendKind::Driver,
            models: parsed.models,
            supports_fork: parsed.supports_fork,
            supports_rollback: parsed.supports_rollback,
            supports_quota_signals: parsed.supports_quota_signals,
            supports_images: parsed.supports_images,
        })
    }

    fn plan_usage(&mut self) -> Result<Option<PlanUsage>, BackendError> {
        if !self.tells_plan_usage {
            return Ok(None);
        }
        let raw = self.transport.ensure_transport()?.call_with_handler(
            methods::PLAN_USAGE,
            &json!({}),
            |writer, msg| reject_unexpected_incoming(writer, msg, "method not handled"),
        )?;
        Ok(serde_json::from_value::<PlanUsageAnswer>(raw)?.plan)
    }

    fn open_session(&mut self, req: &SessionOpenRequest) -> Result<SessionHandle, BackendError> {
        let params = serde_json::to_value(req)?;
        let raw = self.transport.ensure_transport()?.call_with_handler(
            methods::SESSION_OPEN,
            &params,
            |writer, msg| reject_unexpected_incoming(writer, msg, "method not handled"),
        )?;
        let res: DriverSessionResult = serde_json::from_value(raw)?;
        Ok(SessionHandle {
            provider_id: self.provider_id().to_owned(),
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
            images: &req.images,
            extra_usage: req.extra_usage,
        })?;
        let mut events = Vec::new();
        let mut quota_exhausted: Option<QuotaExhaustedEvent> = None;
        let (timeout, waits) = self.transport.turn_limit();
        let raw = self.transport.ensure_transport()?.call_turn(
            methods::PROMPT,
            &params,
            (timeout, &waits),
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
        );
        // One that already did something is no lost conversation: sent again,
        // the prompt would do its work twice.
        let raw = raw.map_err(|err| match err {
            BackendError::RpcError { code, message }
                if code == CONVERSATION_LOST && events.is_empty() =>
            {
                BackendError::ConversationLost(message)
            }
            err => err,
        })?;
        let parsed: DriverPromptResult = serde_json::from_value(raw)?;
        Ok(TurnReport {
            session_id: req.session_id.clone(),
            events,
            quota_exhausted,
            stop_reason: parsed.stop_reason,
        })
    }

    fn cancel_handle(&mut self, session_id: &str) -> Result<CancelHandle, BackendError> {
        let transport = self.transport.ensure_transport()?;
        Ok(CancelHandle {
            writer: transport.writer(),
            process: transport.process(),
            method: methods::CANCEL,
            session: Arc::new(Mutex::new(session_id.to_owned())),
        })
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        if let Some(mut transport) = self.transport.take_transport() {
            let _ = transport.send_notification(methods::SHUTDOWN, &Value::Null);
            transport.shutdown()?;
        }
        Ok(())
    }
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
