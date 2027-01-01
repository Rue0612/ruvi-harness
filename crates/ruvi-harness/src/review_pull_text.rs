//! What the pull request of a review says: the agent's own title and text,
//! and then what the harness knows of each change and test (decision 0147).
//! Ruvi leaves out the lines about changes the user rejected.

use std::collections::BTreeMap;

use ruvi_harnessd::chats::sent::SentCode;
use ruvi_harnessd::hidden_chars::without_hidden;
use ruvi_harnessd::proofs::{GATES_NODE_ID, PROOFS_TAG};
use serde_json::{Value, json};

use crate::review::Work;
use crate::review_proofs::PROOF_PROBLEMS_NODE_ID;
use crate::review_sent::Sent;

/// Over the changes, and over the tests. The tests ran before the user chose.
const CHANGES: &str = "## Changes";
const CHECKED: &str = "## Checked with all of the proposed changes";
/// Before the lines in the title of a change on the map.
const SPAN_MARK: &str = " · L";
/// Starts a new line in the same item of a list.
const UNDER_ITEM: &str = "\n  ";
/// How issues of GitHub can also be written, before the number.
const ISSUE_PREFIX: &str = "gh-";
/// What GitHub makes a link of without `://`.
const BARE_LINK: &str = "www.";

/// Whether a review can become a pull request before the user reads it
/// (decision 0155), and what it waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Direct {
    /// The user reads it first, as always.
    #[default]
    No,
    /// The user asked for it. The agent still writes its title and text.
    AfterWords,
    /// Nothing but the tests is missing.
    AfterTests,
}

impl Direct {
    /// For a review that is `wanted` so, and that the agent `explains`.
    pub(crate) const fn of(wanted: bool, explains: bool) -> Self {
        match (wanted, explains) {
            (false, _) => Self::No,
            (true, true) => Self::AfterWords,
            (true, false) => Self::AfterTests,
        }
    }

    /// The agent wrote what it had to say, or never will.
    pub(crate) fn explained(self) -> Self {
        Self::of(self != Self::No, false)
    }
}

/// A review and its pull request.
#[derive(Clone, Default)]
pub(crate) struct Pull {
    /// The code in the chat's pull request that this review starts from.
    pub on: Option<SentCode>,
    /// The title and the text the agent wrote.
    pub title: Option<String>,
    pub text: Option<String>,
    /// What the agent wrote of each change, by its node.
    pub words: BTreeMap<String, String>,
    /// The nodes of the last tests.
    pub tests: Vec<Value>,
    /// What Ruvi was told last.
    pub told: Value,
    pub direct: Direct,
    /// Where the code of every chat's pull request is.
    pub sent: Sent,
}

impl Pull {
    /// `pullRequest` of `review/propose` and `review/update`, for the review
    /// of `work` whose map has `nodes`.
    pub(crate) fn wire(&self, work: &Work, nodes: &[Value]) -> Value {
        if work.of_team {
            // Its next task starts from the user's files.
            return json!({ "offer": false });
        }
        let mut wire = json!({ "body": self.body(nodes) });
        if let Some(title) = self.title.as_ref().or(work.title.as_ref()) {
            wire["title"] = json!(title);
        }
        if let Some(on) = &self.on {
            wire["continues"] =
                json!({ "branch": on.branch, "commit": on.commit, "ticket": on.ticket });
        }
        wire
    }

    fn body(&self, nodes: &[Value]) -> Vec<Value> {
        let mut parts = Vec::new();
        if let Some(text) = &self.text {
            parts.push(json!({ "text": without_references(text) }));
        }
        let is_test = |node: &Value| {
            let mut tags = node["tags"].as_array().into_iter().flatten();
            tags.any(|tag| tag == PROOFS_TAG)
        };
        let changes = nodes.iter().filter(|node| !is_test(node));
        with_heading(
            &mut parts,
            CHANGES,
            changes.filter_map(|node| self.change(node)).collect(),
        );
        with_heading(
            &mut parts,
            CHECKED,
            self.tests.iter().filter_map(test).collect(),
        );
        parts
    }

    /// The line about the change of `node`: what the agent wrote of it, and
    /// under that where it is. None when the node is about no change.
    fn change(&self, node: &Value) -> Option<Value> {
        let (target, title) = (target(node)?, node["title"].as_str()?);
        let path = target["file"].as_str()?;
        let place = place(title, path);
        let words = node["id"].as_str().and_then(|id| self.words.get(id));
        let text = words.map_or_else(
            || format!("- {place}"),
            |words| format!("- {}{UNDER_ITEM}{place}", without_references(words)),
        );
        Some(json!({ "text": text, "target": target }))
    }
}

fn with_heading(parts: &mut Vec<Value>, heading: &str, lines: Vec<Value>) {
    if !lines.is_empty() {
        parts.push(json!({ "text": heading }));
        parts.extend(lines);
    }
}

/// Where the change that the map calls `title` is, such as
/// `` `save` in `src/a.rs`, lines 3–5 ``.
fn place(title: &str, path: &str) -> String {
    if title == path {
        return code(path);
    }
    let span = title.rsplit_once(SPAN_MARK).and_then(|(name, lines)| {
        let (first, last) = lines.split_once('–')?;
        let (first, last) = (first.parse::<u32>().ok()?, last.parse::<u32>().ok()?);
        Some((name, first, last))
    });
    match span {
        None => format!("{} in {}", code(title), code(path)),
        Some((name, first, last)) if first == last => {
            format!("{} in {}, line {first}", code(name), code(path))
        }
        Some((name, first, last)) => {
            format!("{} in {}, lines {first}–{last}", code(name), code(path))
        }
    }
}

/// The line about the test or the checks of `node`. What stopped a test is
/// only for the user.
fn test(node: &Value) -> Option<Value> {
    if node["id"] == PROOF_PROBLEMS_NODE_ID {
        return None;
    }
    if node["id"] == GATES_NODE_ID {
        let checks = node["body"].as_str()?;
        return Some(json!({ "text": format!("- {}", without_references(checks)) }));
    }
    let mut line = json!({ "text": format!("- {}", code(node["title"].as_str()?)) });
    if let Some(target) = target(node) {
        line["target"] = target;
    }
    Some(line)
}

/// Where `node` is in the review, without what only a map needs.
fn target(node: &Value) -> Option<Value> {
    let target = node["target"].as_object()?;
    if target.get("kind")? != "review" {
        return None;
    }
    let kept = ["file", "line", "endLine", "side"];
    let kept = kept
        .iter()
        .filter_map(|&name| Some((name.to_owned(), target.get(name)?.clone())));
    Some(Value::Object(kept.collect()))
}

/// `text` as code: a name in it is no Markdown, and mentions nobody.
fn code(text: &str) -> String {
    let text = without_hidden(text).replace('`', "'");
    format!(
        "`{}`",
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

/// Whether `word` has a character written by its name or number, such as
/// `&commat;` for `@`.
fn has_entity(word: &str) -> bool {
    word.split_once('&')
        .is_some_and(|(_, rest)| rest.contains(';'))
}

/// Whether `word` at the start of a line would make it a heading, a list, a
/// quote, or anything else but a paragraph.
fn opens_block(word: &str) -> bool {
    let digits = word.trim_start_matches(|c: char| c.is_ascii_digit());
    let is_number = digits.len() < word.len() && [".", ")"].contains(&digits);
    is_number
        || word.starts_with(['>', '|'])
        || word.starts_with("~~~")
        || !word.contains(char::is_alphanumeric)
}

/// `text` in one paragraph, with everything in it that could tell somebody,
/// close an issue or be a link as code, and a start that would make it
/// another kind of text. Characters that nobody sees are left out. The agent
/// wrote it.
fn without_references(text: &str) -> String {
    let refers = |word: &str| {
        let lower = word.to_ascii_lowercase();
        let numbered =
            |(at, _): (usize, &str)| word[at + 1..].starts_with(|c: char| c.is_ascii_digit());
        word.contains(['@', '<', '[', '`', '$'])
            || word.contains("://")
            || word.match_indices('#').any(numbered)
            || [ISSUE_PREFIX, BARE_LINK]
                .iter()
                .any(|start| lower.contains(start))
            || has_entity(word)
    };
    let word = |(at, word): (usize, &str)| {
        if refers(word) || (at == 0 && opens_block(word)) {
            code(word)
        } else {
            word.to_owned()
        }
    };
    without_hidden(text)
        .split_whitespace()
        .enumerate()
        .map(word)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
#[path = "review_pull_text_tests.rs"]
mod tests;
