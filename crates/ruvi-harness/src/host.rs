//! Thin wrapper around [`ruvi_plugin_sdk::tokio::host::Host`] adding
//! cancellable requests (`start_request` + `cancel`) for timed-out permission
//! dialogs (`$/cancelRequest`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_plugin_sdk::protocol::Capability;
pub use ruvi_plugin_sdk::tokio::host::HostError;
use ruvi_plugin_sdk::tokio::host::{Host as SdkHost, INTERNAL_ERROR, JSONRPC};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// Minimal grants this thin UI plugin needs inside Ruvi's sandbox (ADR 0015),
/// as named in the plugin's `allow` list.
pub(crate) const REQUIRED_GRANTS: &[Capability] = &[
    Capability::Ui,
    Capability::Review,
    Capability::EditorRead,
    Capability::ProjectRead,
    Capability::ListenLocal,
];

/// Method name for cancelling an in-flight request (`$/cancelRequest`).
pub(crate) const CANCEL_REQUEST: &str = "$/cancelRequest";

/// `$/cancelRequest` notification parameters: cancels an in-flight request by
/// JSON-RPC id (e.g. an expired `ui/confirm` modal). Older Ruvi hosts ignore
/// unknown notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct CancelRequestParams {
    id: u64,
}

/// Starting JSON-RPC id for cancellable requests, kept disjoint from the SDK's
/// sequential ids (`1..`) so responses never collide.
const CANCELLABLE_ID_BASE: u64 = 1 << 32;

type Waiter = oneshot::Sender<Result<Value, HostError>>;

struct Inner {
    sdk: SdkHost,
    out: mpsc::UnboundedSender<Value>,
    next_cancel_id: AtomicU64,
    cancellable: Mutex<HashMap<u64, Waiter>>,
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
                sdk: SdkHost::new(out.clone()),
                out,
                next_cancel_id: AtomicU64::new(CANCELLABLE_ID_BASE),
                cancellable: Mutex::new(HashMap::new()),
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
        let id = self.inner.next_cancel_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.lock_cancellable().insert(id, tx);
        let message = json!({ "jsonrpc": JSONRPC, "id": id, "method": method, "params": params });
        if self.inner.out.send(message).is_err() {
            self.lock_cancellable().remove(&id);
            return Err(HostError::internal("Ruvi is gone"));
        }
        Ok((id, rx))
    }

    /// Cancels an in-flight request started via [`Self::start_request`]:
    /// forgets its waiter so any late answer is ignored, and sends
    /// `$/cancelRequest` so Ruvi can dismiss the active UI. Older Ruvi hosts
    /// ignore unknown notifications cleanly.
    pub fn cancel(&self, id: u64) {
        self.lock_cancellable().remove(&id);
        self.notify(CANCEL_REQUEST, &CancelRequestParams { id });
    }

    /// Sends a request and waits for Ruvi's answer.
    pub async fn request<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<R, HostError> {
        self.inner.sdk.request(method, params).await
    }

    /// Sends a notification; nothing comes back.
    pub fn notify<P: Serialize>(&self, method: &str, params: &P) {
        self.inner.sdk.notify(method, params);
    }

    /// Answers a request from Ruvi.
    pub fn respond(&self, id: &Value, result: Result<Value, HostError>) {
        self.inner.sdk.respond(id, result);
    }

    /// Wakes any pending request waiters and asks the writer to stop after the
    /// messages already queued.
    pub fn close(&self) {
        self.lock_cancellable().clear();
        self.inner.sdk.close();
    }

    /// Hands Ruvi's answer to the request that waits for it. Unknown ids are
    /// ignored (the waiter gave up).
    pub fn complete(&self, message: &Value) {
        if let Some(id) = message.get("id").and_then(Value::as_u64)
            && let Some(waiter) = self.lock_cancellable().remove(&id)
        {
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
            return;
        }
        self.inner.sdk.complete(message);
    }

    fn lock_cancellable(&self) -> MutexGuard<'_, HashMap<u64, Waiter>> {
        self.inner
            .cancellable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
