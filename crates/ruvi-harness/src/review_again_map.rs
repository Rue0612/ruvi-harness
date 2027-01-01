//! What the user does on the map of an open review.

use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::Value;

use super::Tests;
use crate::review_heads::lock;
use crate::review_proofs::PROOF_RETRY_ACTION_ID;
use crate::review_rejoin::REJOIN_ACTION_ID;

impl Tests {
    /// Takes a `ui/flow/closed`: without its map a review's results have
    /// nowhere to go, so its tests stop and it is only joined from now on.
    pub(crate) fn closed(&self, params: &Value) {
        for waiting in lock(&self.0).open.values_mut() {
            let gone = waiting.flow.take_if(|flow| *flow == params["flow"]);
            if gone.is_some() {
                waiting.map_closed();
            }
            if gone.is_some() && waiting.running.is_some() {
                // Another map of it needs tests of its own.
                waiting.wanted += 1;
                waiting.stop();
            }
        }
    }

    /// Takes a `ui/flow/action` of an open review's walkthrough: Rejoin
    /// or Retry proofs.
    pub(crate) fn action(&self, host: &Host, params: &Value) {
        let flow = &params["flow"];
        match params["action"].as_str() {
            Some(REJOIN_ACTION_ID) => {
                if let Some(review) = self.review_of(flow) {
                    self.again(host, &[review]);
                }
            }
            Some(PROOF_RETRY_ACTION_ID) => {
                let review = lock(&self.0)
                    .open
                    .iter_mut()
                    .find(|(_, w)| w.flow.as_ref() == Some(flow) && !w.stale)
                    .map(|(&id, w)| {
                        w.wanted += 1;
                        id
                    });
                if let Some(review) = review {
                    self.test(host, review);
                }
            }
            _ => {}
        }
    }

    /// The review whose map is `flow`.
    fn review_of(&self, flow: &Value) -> Option<u64> {
        let state = lock(&self.0);
        let mut open = state.open.iter();
        open.find(|(_, w)| w.flow.as_ref() == Some(flow))
            .map(|(&id, _)| id)
    }
}
