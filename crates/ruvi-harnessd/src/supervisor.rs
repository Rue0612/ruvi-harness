//! Core supervisor state, global cross-project quotas, and basic JSON-RPC
//! health/status dispatcher for `ruvi-harnessd` (Ruvi ADR 0015).

use std::path::PathBuf;

use collective::store::CollectiveStore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Default maximum concurrent agents across all projects and sessions.
pub const DEFAULT_MAX_GLOBAL_AGENTS: usize = 4;
/// Default maximum concurrent Zone C console commands across all projects.
pub const DEFAULT_MAX_GLOBAL_COMMANDS: usize = 4;
/// JSON-RPC version string.
const JSONRPC_VERSION: &str = "2.0";
/// JSON-RPC error code: method not found.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC error code: invalid params.
pub const INVALID_PARAMS: i64 = -32602;

/// Global cross-project execution quotas owned exclusively by `ruvi-harnessd`
/// (Zone B). Repository-local configs can never override these caps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalQuotas {
    /// Maximum concurrent agents allowed across all projects and clients.
    pub max_global_agents: usize,
    /// Maximum concurrent console commands allowed across all projects.
    pub max_global_commands: usize,
}

impl Default for GlobalQuotas {
    fn default() -> Self {
        Self {
            max_global_agents: DEFAULT_MAX_GLOBAL_AGENTS,
            max_global_commands: DEFAULT_MAX_GLOBAL_COMMANDS,
        }
    }
}

/// Top-level supervisor state for `ruvi-harnessd`.
#[derive(Clone, Debug)]
pub struct Supervisor {
    collective: CollectiveStore,
    quotas: GlobalQuotas,
}

impl Supervisor {
    /// Creates a new supervisor backed by `data_dir` and `quotas`.
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>, quotas: GlobalQuotas) -> Self {
        Self {
            collective: CollectiveStore::new(data_dir),
            quotas,
        }
    }

    /// The underlying standalone [`CollectiveStore`].
    #[must_use]
    pub fn collective(&self) -> &CollectiveStore {
        &self.collective
    }

    /// Configured global cross-project quotas.
    #[must_use]
    pub const fn quotas(&self) -> GlobalQuotas {
        self.quotas
    }

    /// Handles one daemon JSON-RPC request over the verified local socket.
    #[must_use]
    pub fn handle_request(&self, message: &Value) -> Option<Value> {
        let id = message.get("id")?.clone();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Some(json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "error": { "code": INVALID_PARAMS, "message": "missing method" }
            }));
        };
        let result = match method {
            "daemon/ping" => Ok(json!({ "ok": true })),
            "daemon/status" => {
                let capsules = self.collective.list_capsules().map_or(0, |list| list.len());
                Ok(json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "dataDir": self.collective.data_dir(),
                    "capsules": capsules,
                    "quotas": self.quotas,
                }))
            }
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        };
        Some(match result {
            Ok(res) => json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": res }),
            Err((code, msg)) => json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "error": { "code": code, "message": msg }
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervisor_answers_ping_and_status_with_global_quotas() {
        let tmp = tempfile::tempdir().unwrap();
        let sup = Supervisor::new(tmp.path(), GlobalQuotas::default());

        let ping = sup
            .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "daemon/ping" }))
            .unwrap();
        assert_eq!(ping["result"]["ok"], true);

        let status = sup
            .handle_request(&json!({ "jsonrpc": "2.0", "id": 2, "method": "daemon/status" }))
            .unwrap();
        assert_eq!(
            status["result"]["quotas"]["max_global_agents"],
            DEFAULT_MAX_GLOBAL_AGENTS
        );
        assert_eq!(status["result"]["capsules"], 0);
    }
}
