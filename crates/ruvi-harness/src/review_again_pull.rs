//! What the agent explains of an open review, on its map and in the pull
//! request that it can become.

use std::sync::Arc;

use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use super::Tests;
use super::direct::send_now;
use crate::review_heads::lock;
use crate::review_rejoin::flow_update;
use crate::review_words::{WRITING, ask};

impl Tests {
    /// Has the agent of `review` explain its work on its map, or with
    /// `kept_only` shows what it explained before.
    pub(crate) fn explain(&self, host: &Host, review: u64, kept_only: bool) {
        let Some(opened) = self.waiting(review) else {
            return;
        };
        if !kept_only {
            opened.outcomes.explained(review, Some(WRITING.to_owned()));
        }
        let (tests, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            let words = ask(&opened, kept_only).await;
            opened.outcomes.explained(review, words.note.clone());
            let paths = words.paths.clone();
            tests
                .show_nodes(&host, review, false, |now| {
                    words.add_to(&mut now.raw_nodes);
                    (now.pull.title, now.pull.text) = (words.pull_title, words.pull_text);
                    now.pull.words = words.by_node;
                    now.pull.direct = now.pull.direct.explained();
                })
                .await;
            tests.tell_steps(&host, review, paths).await;
            tests.tell_pull_request(&host, review);
            tests.ask_direct(&host, review).await;
        });
    }

    /// Gives the map of `review` the same work told as steps, if the agent
    /// did. They only name nodes, so they stay right when the nodes change.
    async fn tell_steps(&self, host: &Host, review: u64, paths: Vec<Value>) {
        let flow = lock(&self.0).open.get(&review).and_then(|w| w.flow.clone());
        if let Some(flow) = flow.filter(|_| !paths.is_empty()) {
            flow_update(host, &flow, &json!({ "paths": paths })).await;
        }
    }

    /// Tells Ruvi what the pull request of `review` says now, unless it knows.
    pub(super) fn tell_pull_request(&self, host: &Host, review: u64) {
        let mut state = lock(&self.0);
        let Some(waiting) = state.open.get_mut(&review) else {
            return;
        };
        let opened = Arc::make_mut(&mut waiting.opened);
        let now = opened.pull.wire(&opened.work, &opened.nodes);
        if now == opened.pull.told {
            return;
        }
        opened.pull.told = now.clone();
        let params = json!({ "review": review, "changes": [], "pullRequest": now });
        // Sent under the lock, so nothing that is told later comes first.
        let told = send_now::<Value>(host, methods::REVIEW_UPDATE, params);
        tokio::spawn(async move {
            if let Err(err) = told.await {
                let why = err.message;
                eprintln!("ruvi-harness: review {review} has no text for its pull request: {why}");
            }
        });
    }

    /// The last tests of `review` gave `nodes`.
    pub(super) fn tested_with(&self, review: u64, nodes: &[Value]) {
        if let Some(waiting) = lock(&self.0).open.get_mut(&review) {
            let opened = Arc::make_mut(&mut waiting.opened);
            nodes.clone_into(&mut opened.pull.tests);
        }
    }
}
