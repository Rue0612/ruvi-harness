//! The agent's own explanations on the map of its review
//! (`docs/walkthrough-design.md` §5): asked once, when the review opens, and
//! put before what the harness checked.

use std::collections::BTreeMap;

use crate::daemon::DaemonClient;
use ruvi_harnessd::explain::steps::CHECKS;
use ruvi_harnessd::explain::words::{PULL_TEXT_ID, PULL_TITLE_ID};
use ruvi_harnessd::proofs::{GATES_NODE_ID, PROOFS_TAG};
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, SUMMARY_NODE_ID, clip};
use serde_json::{Value, json};

use crate::chat_output::{clean, turn_spend};
use crate::review_checks::add_to_line;
use crate::review_proofs::{OpenedReview, PROOF_PROBLEMS_NODE_ID};
use crate::review_rejoin::REJOIN_STALE_NODE_ID;

/// Daemon method that asks the agent.
const REVIEW_WORDS: &str = "review/words";
/// Opens what the agent wrote, so nobody takes it for a checked fact.
const AGENT_SAYS: &str = "The agent says:";
/// Opens the facts under it, which nobody but the harness wrote.
const CHECKED: &str = "Checked, not from the agent:";
/// The same once another AI says something in the node too.
const CHECKED_ALONE: &str = "Checked, not from an AI:";
/// Marks the box of a part that nobody explained, on its second line.
const NOT_EXPLAINED: &str = " · Not explained";
const NOT_EXPLAINED_STYLE: &str = "warn";
/// The review's block in the chat while the agent writes.
pub(crate) const WRITING: &str = "The agent is explaining this work…";
/// The group of the harness's own steps, and each with its node. The daemon
/// keeps the agent from a group of this name.
const CHECK_STEPS: [(&str, &str); 3] = [
    ("This review is out of date", REJOIN_STALE_NODE_ID),
    ("Some of it could not be tested", PROOF_PROBLEMS_NODE_ID),
    ("The checks of the whole project", GATES_NODE_ID),
];
/// Least room worth using after a node's facts, in characters.
const LEAST_ROOM: usize = 40;

/// How the agent explained a review.
pub(crate) struct Words {
    /// By node.
    pub by_node: BTreeMap<String, String>,
    /// What the review's block in the chat says of it, if anything.
    pub note: Option<String>,
    /// The title and the text of the review's pull request.
    pub pull_title: Option<String>,
    pub pull_text: Option<String>,
    /// The same work as steps, as `ui/flow/update` takes them.
    pub paths: Vec<Value>,
}

/// Asks the agent of `opened` about its nodes, or with `kept_only` only for
/// what it wrote before. A failure is a note: the map has its facts anyway.
pub(crate) async fn ask(opened: &OpenedReview, kept_only: bool) -> Words {
    let work = &opened.work;
    let parts = questions(&opened.raw_nodes);
    let mut nodes = parts.clone();
    if !work.of_team && !nodes.is_empty() {
        let extra = [PULL_TITLE_ID, PULL_TEXT_ID];
        nodes.extend(extra.map(|id| json!({ "id": id, "title": id })));
    }
    let socket = work.target.socket.clone();
    let params = json!({
        "repoPath": work.target.project_root,
        "id": work.target.id,
        "base": work.base,
        "head": work.head,
        "nodes": nodes,
        "keptOnly": kept_only,
    });
    let call = move || DaemonClient::new(socket).call(REVIEW_WORDS, &params);
    let answer = match tokio::task::spawn_blocking(call).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(err)) => return no_words(&err.to_string()),
        Err(err) => return no_words(&err.to_string()),
    };
    let mut by_node: BTreeMap<String, String> =
        serde_json::from_value(answer["words"].clone()).unwrap_or_default();
    let has_text = |node: &&Value| by_node.contains_key(node["id"].as_str().unwrap_or_default());
    let explained = parts.iter().filter(has_text).count();
    let spend = turn_spend(&answer["turnUsage"]);
    let note = note_of(explained, parts.len() - explained, spend);
    let mut pull = |id| by_node.remove(id).map(|text: String| one_line(&text));
    let (pull_title, pull_text) = (pull(PULL_TITLE_ID), pull(PULL_TEXT_ID));
    Words {
        by_node,
        note,
        pull_title,
        pull_text,
        paths: with_checks(answer["paths"].as_array().cloned()),
    }
}

/// What the chat and the first box say once `explained` parts have a text and
/// `missing` ones don't, for what `spend` says.
fn note_of(explained: usize, missing: usize, spend: Option<String>) -> Option<String> {
    let said = match (explained, missing) {
        (0, _) if spend.is_none() => return None,
        (0, _) => "The agent explained nothing".to_owned(),
        (_, 0) => "Explained by the agent".to_owned(),
        (_, 1) => "Explained by the agent, except 1 part".to_owned(),
        _ => format!("Explained by the agent, except {missing} parts"),
    };
    Some(match spend {
        Some(spend) => format!("{said} · {spend}"),
        None => said,
    })
}

fn no_words(why: &str) -> Words {
    Words {
        by_node: BTreeMap::new(),
        note: Some(format!("Not explained by the agent: {}", clean(why))),
        pull_title: None,
        pull_text: None,
        paths: Vec::new(),
    }
}

/// The agent's `paths` and then what the harness checked, whose nodes come
/// and go: Ruvi shows a step only while one of its nodes is on the map.
/// Nothing when the agent told no steps, and the map keeps its groups.
fn with_checks(paths: Option<Vec<Value>>) -> Vec<Value> {
    let mut paths = paths.unwrap_or_default();
    if !paths.is_empty() {
        let step = |(title, id): (&str, &str)| json!({ "title": title, "nodes": [id] });
        let steps: Vec<Value> = CHECK_STEPS.into_iter().map(step).collect();
        paths.push(json!({ "title": CHECKS, "group": true, "steps": steps }));
    }
    paths
}

/// The nodes the agent can explain: its work, not the harness's proofs.
fn questions(nodes: &[Value]) -> Vec<Value> {
    let question = |node: &Value| json!({ "id": node["id"], "title": node["title"], "path": node["target"]["file"] });
    nodes
        .iter()
        .filter(|node| is_work(node))
        .map(question)
        .collect()
}

/// Whether `node` is work of the agent, and not a proof of the harness.
fn is_work(node: &Value) -> bool {
    let mut tags = node["tags"].as_array().into_iter().flatten();
    !tags.any(|tag| tag == PROOFS_TAG)
}

impl Words {
    /// Puts each text before its node's facts, which stay whole, and has the
    /// summary say the cost. A line of the agent can't pass for a fact: its
    /// text is one paragraph, and the facts say whose they are. A part that
    /// shows no text is marked.
    pub(crate) fn add_to(&self, nodes: &mut [Value]) {
        for node in nodes {
            let id = node["id"].as_str().unwrap_or_default();
            let mut facts = node["body"].as_str().unwrap_or_default().to_owned();
            let note = self.note.as_ref().filter(|_| id == SUMMARY_NODE_ID);
            if let Some(note) = note {
                let room = MAX_NODE_BODY_CHARS.saturating_sub(facts.chars().count() + 1);
                if room >= LEAST_ROOM {
                    facts = with_line(&facts, &clip(&format!("{note}."), room));
                }
            }
            let text = self.by_node.get(id);
            match text.and_then(|text| with_words(text, &facts)) {
                Some(whole) => facts = whole,
                None if is_work(node) => {
                    add_to_line(node, NOT_EXPLAINED, NOT_EXPLAINED_STYLE);
                }
                None => {}
            }
            if !facts.is_empty() {
                node["body"] = json!(facts);
            }
        }
    }
}

/// `body` with `line` after it, on a line of its own.
pub(crate) fn with_line(body: &str, line: &str) -> String {
    let gap = if body.is_empty() || line.is_empty() {
        ""
    } else {
        "\n"
    };
    format!("{body}{gap}{line}")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `body` with the checked fact `line` after it. When a node has no room for
/// both, what the agent says is cut, and the facts stay.
pub(crate) fn with_fact(body: &str, line: &str) -> String {
    let whole = with_line(body, line);
    if whole.chars().count() <= MAX_NODE_BODY_CHARS {
        return whole;
    }
    let (words, facts) = body.split_once("\n\n").unwrap_or((body, ""));
    let facts = with_line(facts, line);
    let room = MAX_NODE_BODY_CHARS.saturating_sub(facts.chars().count() + 2);
    if room < LEAST_ROOM {
        return clip(&facts, MAX_NODE_BODY_CHARS);
    }
    format!("{}\n\n{facts}", clip(words, room))
}

/// `body` with what another AI `found`, unproven, before the checked facts.
/// When a node has no room for all, the facts stay, and what the agent says is
/// cut first.
pub(crate) fn with_found(body: &str, found: &str) -> String {
    let checked = format!("{CHECKED}\n");
    let (words, facts) = match body.split_once(&checked) {
        Some((words, facts)) => (words.trim_end(), facts),
        None => ("", body),
    };
    let after = if facts.is_empty() {
        String::new()
    } else {
        format!("\n\n{CHECKED_ALONE}\n{facts}")
    };
    let room = MAX_NODE_BODY_CHARS.saturating_sub(after.chars().count());
    if room < LEAST_ROOM {
        return clip(&format!("{found}{after}"), MAX_NODE_BODY_CHARS);
    }
    let found = clip(found, room);
    let left = room.saturating_sub(found.chars().count() + 2);
    if words.is_empty() || left < LEAST_ROOM {
        return found + &after;
    }
    format!("{}\n\n{found}{after}", clip(words, left))
}

/// What the agent says, cut to the room `facts` leave in a node, then them.
/// `None` when they leave none.
fn with_words(text: &str, facts: &str) -> Option<String> {
    let text = one_line(text);
    let after = if facts.is_empty() {
        String::new()
    } else {
        format!("\n\n{CHECKED}\n{facts}")
    };
    let room = MAX_NODE_BODY_CHARS.saturating_sub(after.chars().count());
    (room >= LEAST_ROOM).then(|| clip(&format!("{AGENT_SAYS} {text}"), room) + &after)
}

#[cfg(test)]
#[path = "review_words_tests.rs"]
mod tests;
