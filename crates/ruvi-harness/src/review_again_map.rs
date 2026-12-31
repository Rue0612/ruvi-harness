//! What the map of a review shows of its tests.

use std::collections::BTreeSet;

use ruvi_harnessd::proofs::{GATES_NODE_ID, PROOFS_TAG};
use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::review_proofs::OpenedReview;

/// The checks' box while the tests run again.
pub(crate) const AGAIN_TITLE: &str = "Testing again";
const AGAIN_BODY: &str =
    "The code this review joins changed. The test results on this map are from before that.";

/// The `ui/flow/update` that shows `nodes` and takes `gone` off the map. A
/// test that the walkthrough had before any proof goes back to how it was.
pub(crate) fn change(
    opened: &OpenedReview,
    mut nodes: Vec<Value>,
    groups: &[Value],
    gone: BTreeSet<String>,
) -> Value {
    let mut remove = Vec::new();
    let again = !gone.is_empty();
    for id in gone {
        match opened.nodes.iter().find(|node| node["id"] == *id) {
            Some(node) => nodes.push(node.clone()),
            None => remove.push(id),
        }
    }
    let mut change = json!({ "upsertNodes": nodes });
    if !remove.is_empty() {
        change["removeNodes"] = json!(remove);
    }
    if again || !groups.is_empty() {
        // Ruvi counts and colors the tests group from its nodes.
        change["groups"] = json!(groups);
    }
    change
}

pub(crate) fn again_node() -> Value {
    json!({
        "id": GATES_NODE_ID,
        "title": AGAIN_TITLE,
        "body": AGAIN_BODY,
        "kind": "explain",
        "target": { "kind": "none" },
        "tags": [PROOFS_TAG],
    })
}

pub(crate) async fn update(host: &Host, flow: &Value, change: &Value) {
    let mut params = change.clone();
    params["flow"] = flow.clone();
    // The walkthrough may be closed by now; nothing else to tell.
    let _ = host
        .request::<_, Value>(methods::UI_FLOW_UPDATE, &params)
        .await;
}
