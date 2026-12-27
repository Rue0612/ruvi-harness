//! The agent's own explanations on the map of its review
//! (`docs/walkthrough-design.md` §5): asked once, when the review opens, and
//! added after what the harness checked.

use std::collections::BTreeMap;

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::proofs::PROOFS_TAG;
use ruvi_harnessd::spend_format::format_turn_spend;
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, MUTATE_NODE_ID, SUMMARY_NODE_ID, clip};
use serde_json::{Value, json};

use crate::chat_output::clean;
use crate::review_proofs::OpenedReview;

/// Daemon method that asks the agent.
const REVIEW_WORDS: &str = "review/words";
/// Opens what the agent wrote, so nobody takes it for a checked fact.
const AGENT_SAYS: &str = "The agent says:";
/// The review's block in the chat while the agent writes.
pub(crate) const WRITING: &str = "The agent is explaining this work…";
/// Least room worth using after a node's facts, in characters.
const LEAST_ROOM: usize = 40;

/// How the agent explained a review.
pub(crate) struct Words {
    /// By node.
    by_node: BTreeMap<String, String>,
    /// What the review's block in the chat says of it, if anything.
    pub note: Option<String>,
}

/// Asks the agent of `opened` about its nodes, or with `kept_only` only for
/// what it wrote before. A failure is a note: the map has its facts anyway.
pub(crate) async fn ask(opened: &OpenedReview, kept_only: bool) -> Words {
    let work = &opened.work;
    let socket = work.target.socket.clone();
    let params = json!({
        "repoPath": work.target.project_root,
        "id": work.target.id,
        "base": work.base,
        "head": work.head,
        "nodes": questions(&opened.raw_nodes),
        "keptOnly": kept_only,
    });
    let call = move || DaemonClient::new(socket).call(REVIEW_WORDS, &params);
    let answer = match tokio::task::spawn_blocking(call).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(err)) => return no_words(&err.to_string()),
        Err(err) => return no_words(&err.to_string()),
    };
    let by_node: BTreeMap<String, String> =
        serde_json::from_value(answer["words"].clone()).unwrap_or_default();
    let usage = &answer["turnUsage"];
    let spend = format_turn_spend(usage["tokens"].as_u64(), usage["costMicros"].as_u64());
    let note = match (by_node.is_empty(), spend) {
        (true, None) => None,
        (true, Some(spend)) => Some(format!("The agent explained nothing · {spend}")),
        (false, None) => Some("Explained by the agent".to_owned()),
        (false, Some(spend)) => Some(format!("Explained by the agent · {spend}")),
    };
    Words { by_node, note }
}

fn no_words(why: &str) -> Words {
    Words {
        by_node: BTreeMap::new(),
        note: Some(format!("Not explained by the agent: {}", clean(why))),
    }
}

/// The nodes the agent can explain: its work, not the harness's tests of it.
fn questions(nodes: &[Value]) -> Vec<Value> {
    let is_work = |node: &&Value| {
        let tags = node["tags"].as_array().into_iter().flatten();
        node["id"] != MUTATE_NODE_ID && !tags.into_iter().any(|tag| tag == PROOFS_TAG)
    };
    let question = |node: &Value| json!({ "id": node["id"], "title": node["title"], "path": node["target"]["file"] });
    nodes.iter().filter(is_work).map(question).collect()
}

impl Words {
    /// Adds each text to its node. The facts stay first and whole, since
    /// they are what the harness checked, and the summary says the cost.
    pub(crate) fn add_to(&self, nodes: &mut [Value]) {
        for node in nodes {
            let id = node["id"].as_str().unwrap_or_default();
            let mut body = node["body"].as_str().unwrap_or_default().to_owned();
            let note = self.note.as_ref().filter(|_| id == SUMMARY_NODE_ID);
            if let Some(note) = note {
                add(&mut body, &format!("{note}."));
            }
            if let Some(text) = self.by_node.get(id) {
                add(&mut body, &format!("{AGENT_SAYS} {text}"));
            }
            if !body.is_empty() {
                node["body"] = json!(body);
            }
        }
    }
}

/// Puts `text` after `body`, cut to what still fits in a node.
fn add(body: &mut String, text: &str) {
    let room = MAX_NODE_BODY_CHARS.saturating_sub(body.chars().count() + 1);
    if room < LEAST_ROOM {
        return;
    }
    if !body.is_empty() {
        body.push(' ');
    }
    body.push_str(&clip(text, room));
}

#[cfg(test)]
#[path = "review_words_tests.rs"]
mod tests;
