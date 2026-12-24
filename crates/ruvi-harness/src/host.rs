//! Calls from the plugin to Ruvi: requests that wait for Ruvi's answer, and
//! notifications. Messages go out through one writer task; answers come back
//! through [`Host::complete`], called by the stdin reader.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::protocol::{CancelRequestParams, methods};

/// JSON-RPC version string.
const JSONRPC: &str = "2.0";
/// Error code used when Ruvi's answer cannot be read; JSON-RPC "internal error".
const INTERNAL_ERROR: i64 = -32603;

/// An error answered by Ruvi, or a failure to reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostError {
    pub code: i64,
    pub message: String,
}

impl HostError {
    fn internal(message: impl Into<String>) -> Self {
        Self {
            code: INTERNAL_ERROR,
            message: message.into(),
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ruvi error {}: {}", self.code, self.message)
    }
}

impl std::error::Error for HostError {}

type Waiter = oneshot::Sender<Result<Value, HostError>>;

struct Inner {
    out: mpsc::UnboundedSender<Value>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Waiter>>,
}

/// A cheap, cloneable handle for talking to Ruvi.
#[derive(Clone)]
pub struct Host {
    inner: Arc<Inner>,
}

impl Host {
    /// A host whose outgoing messages go to `out` (written to stdout by the
    /// writer task).
    #[must_use]
    pub fn new(out: mpsc::UnboundedSender<Value>) -> Self {
        Self {
            inner: Arc::new(Inner {
                out,
                next_id: AtomicU64::new(1),
                pending: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Sends a request and returns its JSON-RPC id along with the oneshot
    /// receiver for Ruvi's answer. Call [`Self::cancel`] with the id to abort
    /// the request and ignore any late answer.
    pub fn start_request<P: Serialize>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<(u64, oneshot::Receiver<Result<Value, HostError>>), HostError> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.lock_pending().insert(id, tx);
        let message = json!({ "jsonrpc": JSONRPC, "id": id, "method": method, "params": params });
        if self.inner.out.send(message).is_err() {
            self.lock_pending().remove(&id);
            return Err(HostError::internal("Ruvi is gone"));
        }
        Ok((id, rx))
    }

    /// Cancels an in-flight request: forgets its waiter so any late answer is
    /// ignored, and sends `$/cancelRequest` so Ruvi can dismiss the active UI.
    /// Older Ruvi hosts ignore unknown notifications cleanly.
    pub fn cancel(&self, id: u64) {
        self.lock_pending().remove(&id);
        self.notify(methods::CANCEL_REQUEST, &CancelRequestParams { id });
    }

    /// Sends a request and waits for Ruvi's answer. Requests that wait for
    /// the user (a question, a review) have no timeout: Ruvi answers when the
    /// user does, or the plugin stops.
    pub async fn request<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<R, HostError> {
        let (_id, rx) = self.start_request(method, params)?;
        let value = rx
            .await
            .map_err(|_| HostError::internal("Ruvi is gone"))??;
        serde_json::from_value(value)
            .map_err(|err| HostError::internal(format!("bad answer to {method}: {err}")))
    }

    /// Sends a notification; nothing comes back.
    pub fn notify<P: Serialize>(&self, method: &str, params: &P) {
        let message = json!({ "jsonrpc": JSONRPC, "method": method, "params": params });
        // A closed channel means the plugin is stopping; nothing to report to.
        let _ = self.inner.out.send(message);
    }

    /// Answers a request from Ruvi.
    pub fn respond(&self, id: &Value, result: Result<Value, HostError>) {
        let message = match result {
            Ok(result) => json!({ "jsonrpc": JSONRPC, "id": id, "result": result }),
            Err(err) => json!({
                "jsonrpc": JSONRPC,
                "id": id,
                "error": { "code": err.code, "message": err.message },
            }),
        };
        let _ = self.inner.out.send(message);
    }

    /// Asks the writer to stop after the messages already queued.
    pub fn close(&self) {
        let _ = self.inner.out.send(Value::Null);
    }

    /// Hands Ruvi's answer to the request that waits for it. Unknown ids are
    /// ignored (the waiter gave up).
    pub fn complete(&self, message: &Value) {
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            return;
        };
        let Some(waiter) = self.lock_pending().remove(&id) else {
            return;
        };
        let result = match message.get("error") {
            Some(error) => Err(HostError {
                code: error
                    .get("code")
                    .and_then(Value::as_i64)
                    .unwrap_or(INTERNAL_ERROR),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            }),
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        let _ = waiter.send(result);
    }

    fn lock_pending(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Waiter>> {
        // A panic while holding the lock leaves the map usable.
        self.inner
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
