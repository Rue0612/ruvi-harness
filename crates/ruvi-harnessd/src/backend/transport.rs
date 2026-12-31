//! Shared stdio transport lifecycle and incoming-request rejection helpers for
//! [`super::acp::AcpBackend`] and [`super::driver::DriverBackend`].

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ruvi_harness_sandbox::{Launch, Output};
use serde_json::Value;

use super::stdio::{DEFAULT_RPC_TIMEOUT, RpcWriter, StdioJsonRpc};
use super::{BackendError, DEFAULT_TURN_TIMEOUT};
use crate::turn_waits::TurnWaits;

/// Standard JSON-RPC 2.0 error code for an unhandled method.
pub(super) const RPC_METHOD_NOT_FOUND: i64 = -32601;

/// Shared child-process configuration and lazily spawned stdio JSON-RPC
/// transport used by backend adapters.
pub(super) struct BackendTransport {
    provider_id: String,
    program: Box<dyn Launch + Send>,
    pub(super) timeout: Duration,
    pub(super) turn_timeout: Duration,
    pub(super) turn_waits: Arc<TurnWaits>,
    stderr_log: Option<PathBuf>,
    transport: Option<StdioJsonRpc>,
}

impl BackendTransport {
    /// Configures a backend transport to `program`.
    #[must_use]
    pub(super) fn new(
        provider_id: impl Into<String>,
        program: impl Launch + Send + 'static,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            program: Box::new(program),
            timeout: DEFAULT_RPC_TIMEOUT,
            turn_timeout: DEFAULT_TURN_TIMEOUT,
            turn_waits: Arc::default(),
            stderr_log: None,
            transport: None,
        }
    }

    /// Appends the subprocess's stderr to `path` instead of discarding it.
    #[must_use]
    pub(super) fn with_stderr_log(mut self, path: PathBuf) -> Self {
        self.stderr_log = Some(path);
        self
    }

    /// Canonical provider or driver identifier.
    pub(super) fn provider_id(&self) -> &str {
        &self.provider_id
    }

    /// Wall-clock limit for one prompt turn, and the waits that it does not
    /// count.
    pub(super) fn turn_limit(&self) -> (Duration, Arc<TurnWaits>) {
        (self.turn_timeout, Arc::clone(&self.turn_waits))
    }

    /// Lazily spawns the subprocess transport if not yet running.
    pub(super) fn ensure_transport(&mut self) -> Result<&mut StdioJsonRpc, BackendError> {
        if self.transport.is_none() {
            let stderr = match &self.stderr_log {
                Some(path) => Output::File(super::open_private_log(path)?),
                None => Output::Discard,
            };
            let program = self.program.as_mut();
            self.transport = Some(StdioJsonRpc::spawn(program, self.timeout, stderr)?);
        }
        self.transport.as_mut().ok_or(BackendError::TransportClosed)
    }

    /// Takes ownership of the live transport, if one has been spawned.
    pub(super) fn take_transport(&mut self) -> Option<StdioJsonRpc> {
        self.transport.take()
    }

    /// Closes the live transport and terminates the child process if running.
    pub(super) fn shutdown(&mut self) -> Result<(), BackendError> {
        if let Some(mut transport) = self.take_transport() {
            transport.shutdown()?;
        }
        Ok(())
    }
}

/// Replies with `RPC_METHOD_NOT_FOUND` when `msg` is an unexpected incoming
/// JSON-RPC request (carries both `id` and `method`).
pub(super) fn reject_unexpected_incoming(
    writer: &mut RpcWriter,
    msg: &Value,
    message: &str,
) -> Result<(), BackendError> {
    if let (Some(id), Some(_method)) = (msg.get("id"), msg.get("method")) {
        writer.send_error(id, RPC_METHOD_NOT_FOUND, message)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use ruvi_harness_sandbox::Output;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::{BackendTransport, RPC_METHOD_NOT_FOUND, reject_unexpected_incoming};
    use crate::backend::acp::AcpBackend;
    use crate::backend::driver::DriverBackend;
    use crate::backend::stdio::StdioJsonRpc;
    use crate::backend::{AgentBackend, BackendError};

    #[test]
    fn reject_unexpected_incoming_echoes_custom_error_message() {
        let mut cmd = Command::new("cat");
        let mut rpc = StdioJsonRpc::spawn(&mut cmd, Duration::from_secs(5), Output::Discard)
            .expect("spawn cat");
        let err = rpc
            .call_with_handler("probe/unexpected", &Value::Null, |writer, msg| {
                reject_unexpected_incoming(writer, msg, "custom rejection text")
            })
            .expect_err("echoed request should receive method-not-found error");
        assert!(
            matches!(
                err,
                BackendError::RpcError { code, ref message }
                    if code == RPC_METHOD_NOT_FOUND && message == "custom rejection text"
            ),
            "unexpected error: {err:?}"
        );
        rpc.shutdown().expect("shutdown cat");
    }

    #[test]
    fn reject_unexpected_incoming_ignores_notifications_without_id() {
        let mut cmd = Command::new("cat");
        let mut rpc = StdioJsonRpc::spawn(&mut cmd, Duration::from_secs(5), Output::Discard)
            .expect("spawn cat");
        let mut writer = rpc.writer();
        let notification = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {}
        });
        reject_unexpected_incoming(&mut writer, &notification, "should not send")
            .expect("notification should be ignored");
        rpc.shutdown().expect("shutdown cat");
    }

    #[test]
    fn acp_rejects_unexpected_setup_request_with_exact_text() {
        let mut backend = AcpBackend::new("test-acp", Command::new("cat"));
        let err = backend
            .initialize()
            .expect_err("echoed initialize should be rejected as unexpected setup request");
        assert!(
            matches!(
                err,
                BackendError::RpcError { code, ref message }
                    if code == RPC_METHOD_NOT_FOUND && message == "method not handled during setup"
            ),
            "unexpected error: {err:?}"
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn driver_rejects_unexpected_request_with_exact_text() {
        let mut backend = DriverBackend::new("test-driver", Command::new("cat"));
        let err = backend
            .initialize()
            .expect_err("echoed initialize should be rejected as unexpected request");
        assert!(
            matches!(
                err,
                BackendError::RpcError { code, ref message }
                    if code == RPC_METHOD_NOT_FOUND && message == "method not handled"
            ),
            "unexpected error: {err:?}"
        );
        backend.shutdown().expect("shutdown");
    }

    #[test]
    fn shutdown_without_spawn_is_noop() {
        let mut transport = BackendTransport::new("unused", Command::new("cat"));
        assert_eq!(transport.provider_id(), "unused");
        assert!(transport.take_transport().is_none());
        transport.shutdown().expect("unspawned shutdown succeeds");
    }
}
