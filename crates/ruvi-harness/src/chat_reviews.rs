//! What the user does in the reviews of the open chats.

use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::Value;

use super::Chats;
use crate::outcome::Agent;

impl Chats {
    /// Takes a `ui/flow/action` of a review's walkthrough.
    pub fn flow_action(&self, host: &Host, params: &Value) {
        if let Some(reviews) = &self.reviews {
            reviews.mutations.action(host, params);
            reviews.tests.action(host, params);
        }
    }

    /// Takes a `ui/flow/closed`.
    pub fn flow_closed(&self, params: &Value) {
        if let Some(reviews) = &self.reviews {
            reviews.mutations.closed(params);
            reviews.tests.closed(params);
        }
    }

    /// Takes a `review/resolved`. Returns the agent whose work the user
    /// accepted whole.
    pub fn review_resolved(&self, host: &Host, params: Value) -> Option<Agent> {
        if let Some(reviews) = &self.reviews {
            reviews.resolved(host, &params);
        }
        self.outcomes.resolved(params)
    }

    /// Takes a `review/undone`.
    pub fn review_undone(&self, host: &Host, params: &Value) {
        if let Some(reviews) = &self.reviews {
            reviews.undone(host, params);
        }
    }
}
