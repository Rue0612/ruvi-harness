//! Out-of-tree `ruvi-harness-driver` stdio JSON-RPC 2.0 client (Ruvi ADR 0012).
//!
//! Used for thin external provider drivers (`ruvi-antigravity`, `ruvi-claude`,
//! `ruvi-opencode`, and community drivers in any language) exposing richer
//! metadata than base ACP: model catalogs, quota/rate-limit events, and fast
//! session forking.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::stdio::{DEFAULT_RPC_TIMEOUT, RpcWriter, StdioJsonRpc};
use super::{
    AgentBackend, AgentEvent, BackendCapabilities, BackendError, BackendKind, ModelDescriptor,
    PromptRequest, QuotaExhaustedEvent, SessionHandle, SessionOpenRequest, TurnReport,
};

/// Wire protocol version spoken with external `ruvi-harness-driver` binaries.
pub const DRIVER_PROTOCOL_VERSION: u32 = 1;
const RPC_METHOD_NOT_FOUND: i64 = -32601;

/// JSON-RPC method names defined by the `ruvi-harness-driver` v1 protocol.
pub mod methods {
    /// Initialize driver and return capabilities/model catalog.
    pub const INITIALIZE: &str = "driver/initialize";
    /// Open or resume a driver session inside an isolated worktree.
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
}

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
    program: PathBuf,
    args: Vec<OsString>,
    envs: Vec<(OsString, OsString)>,
    timeout: Duration,
    transport: Option<StdioJsonRpc>,
}

impl DriverBackend {
    /// Configures an external driver backend launching `program` with `args`.
    #[must_use]
    pub fn new(
        provider_id: impl Into<String>,
        program: impl Into<PathBuf>,
        args: Vec<OsString>,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            program: program.into(),
            args,
            envs: Vec::new(),
            timeout: DEFAULT_RPC_TIMEOUT,
            transport: None,
        }
    }

    /// Appends environment variables passed to the driver subprocess.
    #[must_use]
    pub fn with_env(mut self, envs: Vec<(OsString, OsString)>) -> Self {
        self.envs = envs;
        self
    }

    /// Overrides the per-RPC wall-clock timeout.
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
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
            let mut cmd = Command::new(&self.program);
            cmd.args(&self.args);
            for (k, v) in &self.envs {
                cmd.env(k, v);
            }
            self.transport = Some(StdioJsonRpc::spawn(&mut cmd, self.timeout)?);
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

    fn send_prompt(&mut self, req: &PromptRequest) -> Result<TurnReport, BackendError> {
        let params = serde_json::to_value(DriverPromptParams {
            session_id: &req.session_id,
            prompt: &req.prompt,
            mode: req.mode,
        })?;
        let mut events = Vec::new();
        let mut quota_exhausted: Option<QuotaExhaustedEvent> = None;
        let raw = self.ensure_transport()?.call_with_handler(
            methods::PROMPT,
            &params,
            |writer, msg| {
                if let (Some(id), Some(_method)) = (msg.get("id"), msg.get("method")) {
                    writer.send_error(id, RPC_METHOD_NOT_FOUND, "method not handled")?;
                    return Ok(());
                }
                if msg.get("method").and_then(Value::as_str) == Some(methods::EVENT)
                    && let Some(param_val) = msg.get("params")
                    && let Ok(event) = serde_json::from_value::<AgentEvent>(param_val.clone())
                {
                    if let AgentEvent::QuotaExhausted(ref ev) = event {
                        quota_exhausted = Some(ev.clone());
                    }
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

    fn cancel(&mut self, session_id: &str) -> Result<(), BackendError> {
        self.ensure_transport()?
            .send_notification(methods::CANCEL, &json!({ "sessionId": session_id }))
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
