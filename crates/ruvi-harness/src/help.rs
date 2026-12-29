//! Reads Ruvi's documentation (`help/topics` and `help/keys`, the `help-read`
//! grant) to send with a prompt, for the agents' `ruvi_help` tool (harness
//! decision `0078`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ruvi_plugin_sdk::protocol::{Capability, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

/// Whether the user lets the agents read Ruvi's documentation.
#[derive(Clone, Debug, Default)]
pub struct HelpAccess(Arc<AtomicBool>);

impl HelpAccess {
    /// Takes what the user granted.
    pub fn set(&self, granted: &[Capability]) {
        let allowed = granted.contains(&Capability::HelpRead);
        self.0.store(allowed, Ordering::Release);
    }

    /// The help with the keys as they are now, `null` when the user does not
    /// allow it, or `None` when Ruvi does not answer.
    pub async fn fetch(&self, host: &Host) -> Option<Value> {
        if !self.0.load(Ordering::Acquire) {
            return Some(Value::Null);
        }
        let mut topics = ask(host, methods::HELP_TOPICS).await?;
        let keys = ask(host, methods::HELP_KEYS).await?;
        Some(json!({ "topics": topics["topics"].take(), "keys": keys }))
    }
}

/// Ruvi's answer to `method`, which takes nothing.
async fn ask(host: &Host, method: &str) -> Option<Value> {
    let answer = host.request::<_, Value>(method, &json!({})).await;
    answer
        .inspect_err(|err| eprintln!("ruvi-harness: cannot read Ruvi's help: {}", err.message))
        .ok()
}

#[cfg(test)]
#[path = "help_tests.rs"]
mod tests;
