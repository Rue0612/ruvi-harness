//! Unified [`AgentBackend`] abstraction, native ACP client ([`acp`]),
//! out-of-tree `ruvi-harness-driver` stdio protocol ([`driver`]), hardened
//! bounded stdio transport ([`stdio`]), and deterministic `TaskCapsule` +
//! `QuotaExhausted` turn lifecycle ([`lifecycle`]) (Ruvi ADRs `0008`, `0012`,
//! `0016`).

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use ruvi_harness_sandbox::ExecutionMode;
use serde::{Deserialize, Serialize};

use self::permission::{PermissionAsk, PermissionDecision, PermissionRequest, deny_all};

pub mod acp;
mod acp_cost;
pub mod driver;
#[cfg(test)]
mod error_text_tests;
pub mod lifecycle;
pub mod permission;
pub mod spawner;
pub mod stdio;

/// Default wall-clock limit for one prompt turn, which runs far longer than an
/// ordinary backend request (30 minutes).
pub const DEFAULT_TURN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Transport flavor backing an [`AgentBackend`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    /// Native Agent Client Protocol (ACP) over stdio JSON-RPC 2.0.
    Acp,
    /// Out-of-tree `ruvi-harness-driver` stdio JSON-RPC 2.0 protocol.
    Driver,
}

/// Catalog entry advertised by a backend or driver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDescriptor {
    /// Provider model identifier (e.g. `claude-sonnet-4`).
    pub id: String,
    /// Human-readable display label.
    pub label: String,
    /// Context window capacity in tokens, if reported.
    #[serde(default)]
    pub context_window: Option<u64>,
}

/// Capabilities reported during backend initialization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendCapabilities {
    /// Canonical provider or driver identifier.
    pub provider_id: String,
    /// Protocol flavor.
    pub kind: BackendKind,
    /// Supported models advertised by the backend, if any.
    #[serde(default)]
    pub models: Vec<ModelDescriptor>,
    /// Whether fast session forking is supported.
    #[serde(default)]
    pub supports_fork: bool,
    /// Whether driver-native rollback is supported.
    #[serde(default)]
    pub supports_rollback: bool,
    /// Whether structured quota/rate-limit events are emitted.
    #[serde(default)]
    pub supports_quota_signals: bool,
}

/// Parameters for opening or resuming a provider session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionOpenRequest {
    /// Stable harness task identifier.
    pub task_id: String,
    /// Confined working directory for the agent (worktree or repo root).
    pub cwd: PathBuf,
    /// Optional model override selected from the catalog.
    #[serde(default)]
    pub model: Option<String>,
    /// Previously persisted provider session id for same-provider KV-cache
    /// resume (ADR 0016).
    #[serde(default)]
    pub resume_session_id: Option<String>,
    /// Portable `TaskCapsule` summary injected on cross-provider handoffs.
    #[serde(default)]
    pub capsule_context: Option<String>,
}

/// Live session identifier returned by [`AgentBackend::open_session`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHandle {
    /// Owning provider identifier.
    pub provider_id: String,
    /// Provider-assigned session handle.
    pub session_id: String,
}

/// Request sent to an active session for one conversational turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptRequest {
    /// Active session handle returned by [`AgentBackend::open_session`].
    pub session_id: String,
    /// User/orchestrator instruction for this turn.
    pub prompt: String,
    /// Active execution mode (`plan` omits mutating tools).
    #[serde(with = "execution_mode_serde")]
    pub mode: ExecutionMode,
}

pub(crate) mod execution_mode_serde {
    use ruvi_harness_sandbox::ExecutionMode;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    /// Serializes [`ExecutionMode`] as `"plan"` or `"build"` without adding
    /// `serde` to `ruvi-harness-sandbox`.
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde(with) requires `&T` parameter signature"
    )]
    pub fn serialize<S>(mode: &ExecutionMode, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let label = match mode {
            ExecutionMode::Plan => "plan",
            ExecutionMode::Build => "build",
        };
        serializer.serialize_str(label)
    }

    /// Deserializes `"plan"` or `"build"` into [`ExecutionMode`].
    pub fn deserialize<'de, D>(deserializer: D) -> Result<ExecutionMode, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "plan" => Ok(ExecutionMode::Plan),
            "build" => Ok(ExecutionMode::Build),
            other => Err(D::Error::unknown_variant(other, &["plan", "build"])),
        }
    }
}

/// Structured quota or rate-limit signal emitted by ACP/drivers (ADR 0016).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaExhaustedEvent {
    /// Provider or driver identifier whose quota ran out.
    pub provider_id: String,
    /// Human-readable quota/rate-limit explanation.
    pub reason: String,
    /// Suggested wait time in seconds before retrying, if known.
    #[serde(default)]
    pub retry_after_secs: Option<u64>,
    /// Upstream HTTP status code (e.g. `429`), if known.
    #[serde(default)]
    pub http_status: Option<u16>,
    /// Whether waiting/retrying on the same provider can recover later.
    #[serde(default = "default_recoverable")]
    pub recoverable: bool,
}

const fn default_recoverable() -> bool {
    true
}

/// Streaming or terminal event produced while executing a prompt turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    /// Incremental assistant output text.
    TextDelta {
        /// Emitted text fragment.
        text: String,
    },
    /// Tool invocation observed during the turn.
    ToolCall {
        /// Tool name.
        tool: String,
        /// Concise sanitized summary of the call.
        summary: String,
    },
    /// What this turn spent since the last such event: never a running total.
    /// An absent figure is unknown, not zero.
    Usage {
        /// Input tokens consumed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_tokens: Option<u64>,
        /// Output tokens generated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_tokens: Option<u64>,
        /// Estimated cost in USD microdollars.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_micros: Option<u64>,
    },
    /// Provider quota or rate limit was hit.
    QuotaExhausted(QuotaExhaustedEvent),
    /// Turn finished cleanly.
    Completed {
        /// Stop reason string reported by the backend.
        stop_reason: String,
    },
}

/// Aggregated result of a single [`AgentBackend::send_prompt`] call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnReport {
    /// Session handle where the turn ran.
    pub session_id: String,
    /// Ordered events collected during the turn.
    #[serde(default)]
    pub events: Vec<AgentEvent>,
    /// Populated when the turn ended due to quota/rate exhaustion.
    #[serde(default)]
    pub quota_exhausted: Option<QuotaExhaustedEvent>,
    /// Final stop reason string, if returned.
    #[serde(default)]
    pub stop_reason: Option<String>,
}

/// Failure spawning, framing, or exchanging RPC messages with a backend.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    /// Subprocess failed to start.
    #[error("failed to spawn agent: {0}")]
    SpawnFailed(io::Error),
    /// Backend closed stdout unexpectedly before answering.
    #[error("agent closed transport unexpectedly")]
    TransportClosed,
    /// The agent process exited, so it can no longer take requests.
    #[error("agent exited ({status}); stop it and start a new one")]
    AgentExited {
        /// How the process ended, such as `exit status: 1` or `signal: 9`.
        status: String,
    },
    /// Backend emitted a single line exceeding `MAX_JSONRPC_LINE_BYTES`.
    #[error("agent message exceeded maximum frame limit ({limit} bytes)")]
    FrameTooLarge {
        /// Enforced frame cap in bytes.
        limit: usize,
    },
    /// Request exceeded the configured wall-clock RPC timeout.
    #[error("agent timed out waiting for `{method}`")]
    Timeout {
        /// Method that timed out.
        method: String,
    },
    /// Backend violated JSON-RPC 2.0 or schema framing rules.
    #[error("agent protocol error: {0}")]
    Protocol(String),
    /// Backend answered with a JSON-RPC error object.
    #[error("agent rpc error ({code}): {message}")]
    RpcError {
        /// JSON-RPC numeric error code.
        code: i64,
        /// Error message returned by the backend.
        message: String,
    },
    /// Underlying I/O error.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// JSON serialization/deserialization error.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// A ready-made cancel notification for one session. It shares the backend's
/// stdin, so it can be sent from another thread while
/// [`AgentBackend::send_prompt`] is still waiting for the turn to end.
pub struct CancelHandle {
    writer: stdio::RpcWriter,
    method: &'static str,
    params: serde_json::Value,
}

impl CancelHandle {
    /// Asks the backend to stop the turn in flight.
    pub fn send(&self) -> Result<(), BackendError> {
        self.writer
            .clone()
            .send_notification(self.method, &self.params)
    }
}

/// What a prompt turn needs from its caller while it runs.
pub trait TurnHooks {
    /// Decides one tool-permission ask.
    fn permission(&mut self, request: &PermissionRequest) -> PermissionDecision;
    /// Sees each event as the backend reports it, before the turn ends.
    fn event(&mut self, event: &AgentEvent) {
        let _ = event;
    }
}

/// [`TurnHooks`] that only answers permission asks.
struct AskOnly<'a, 'f>(&'a mut PermissionAsk<'f>);

impl TurnHooks for AskOnly<'_, '_> {
    fn permission(&mut self, request: &PermissionRequest) -> PermissionDecision {
        (self.0)(request)
    }
}

/// Unified control-plane trait implemented by both native ACP adapters and
/// external `ruvi-harness-driver` processes.
pub trait AgentBackend {
    /// Canonical provider or driver identifier.
    fn provider_id(&self) -> &str;
    /// Initializes the child process and retrieves its capabilities.
    fn initialize(&mut self) -> Result<BackendCapabilities, BackendError>;
    /// Opens a session (or attaches to a resume session handle).
    fn open_session(&mut self, req: &SessionOpenRequest) -> Result<SessionHandle, BackendError>;
    /// Sends one prompt turn and streams events until completion or exhaustion.
    /// Tool permission asks are denied.
    fn send_prompt(&mut self, req: &PromptRequest) -> Result<TurnReport, BackendError> {
        self.send_prompt_asking(req, &mut deny_all)
    }
    /// Like [`Self::send_prompt`], but each tool permission ask goes to `ask`.
    fn send_prompt_asking(
        &mut self,
        req: &PromptRequest,
        ask: &mut PermissionAsk<'_>,
    ) -> Result<TurnReport, BackendError> {
        self.send_prompt_hooked(req, &mut AskOnly(ask))
    }
    /// Like [`Self::send_prompt`], with asks and live events going to `hooks`.
    fn send_prompt_hooked(
        &mut self,
        req: &PromptRequest,
        hooks: &mut dyn TurnHooks,
    ) -> Result<TurnReport, BackendError>;
    /// Requests cancellation of an in-flight turn for `session_id`.
    fn cancel(&mut self, session_id: &str) -> Result<(), BackendError> {
        self.cancel_handle(session_id)?.send()
    }
    /// A handle that cancels `session_id`'s turn from another thread.
    fn cancel_handle(&mut self, session_id: &str) -> Result<CancelHandle, BackendError>;
    /// Gracefully closes transport and terminates the child process.
    fn shutdown(&mut self) -> Result<(), BackendError>;
}
