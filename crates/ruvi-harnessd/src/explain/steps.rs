//! The same work told as steps, in the answer of [`super::words`]: "When"
//! something happens, "Then" these steps, each about some of the numbered
//! items (decision 0155). Ruvi shows them as another look at the same map.

use std::collections::BTreeSet;

use ruvi_harness_sandbox::CanaryRegistry;
use serde::{Deserialize, Serialize};

use super::sanitize;
use super::words::{Node, PULL_TEXT_ID, PULL_TITLE_ID};
use crate::walkthrough::{MAX_NODE_TITLE_CHARS, SUMMARY_NODE_ID, clip};

/// Most paths, and steps in all of them: fewer than Ruvi takes (16 and 64),
/// for what the harness adds.
const MAX_PATHS: usize = 15;
const MAX_STEPS: usize = 60;
/// Longest title of a path, and longest condition, in characters.
const MAX_WHEN_CHARS: usize = 40;
/// The group of the harness's own steps.
pub const CHECKS: &str = "What was checked";
/// The names of the groups that Ruvi and the harness make: the agent's words
/// can't pass for theirs.
const NOT_THE_AGENTS: [&str; 3] = ["Not explained", "Also on this map", CHECKS];
/// How the lines of an answer start, before their colon.
const WHEN: &str = "when";
const GROUP: &str = "group";
const STEP: &str = "step";
/// Parts the numbers of a step from its condition.
const IF: &str = " if ";

/// What is asked after the texts.
const ASK: &str = "After those lines, tell the same work once more as steps, for \
    somebody who has not read the code. Write `When: ` and something that happens, such as \
    `When: You save a file`, and under it one line for each step that follows, in the order in \
    which it happens, with the numbers of the items that do it: `Step 3, 4: The editor checks \
    who else changed it`. When a step happens only sometimes, say so before the colon: \
    `Step 5 if somebody did: It asks what to keep`. Write another `When: ` for each other thing \
    that happens. At the end, put what has no order, such as tests and help, under \
    `Group: ` and its name. Each item but the whole change and the pull request is in exactly \
    one step. A step is a short, full sentence that says who does what, at most 50 characters, \
    with no names from the code. After `When: `, at most 40 characters. Keep the words `When`, \
    `Step`, `if` and `Group` as they are, also when the rest is in another language.";

/// "When" something happens, "Then" its steps, as Ruvi takes them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Path {
    pub title: String,
    /// Whether its steps have no order.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub group: bool,
    pub steps: Vec<Step>,
}

/// What happens, and the nodes that do it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub title: String,
    /// When it happens, if not always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    pub nodes: Vec<String>,
}

/// Whether `node` is a change, which a step can be about.
fn is_change(node: &Node) -> bool {
    ![SUMMARY_NODE_ID, PULL_TITLE_ID, PULL_TEXT_ID].contains(&node.id.as_str())
}

/// What to ask about the steps of `nodes`; nothing when one text says it all.
pub(super) fn ask(nodes: &[Node]) -> Option<&'static str> {
    (nodes.iter().filter(|node| is_change(node)).count() > 1).then_some(ASK)
}

/// `line` after `word` and a colon, whatever the letters of the word.
fn after<'a>(line: &'a str, word: &str) -> Option<&'a str> {
    let (start, rest) = line.trim().split_once(':')?;
    start.trim().eq_ignore_ascii_case(word).then_some(rest)
}

/// `answer` up to its steps, and its steps.
#[must_use]
pub(super) fn split(answer: &str) -> (&str, &str) {
    let mut at = 0;
    for line in answer.split_inclusive('\n') {
        if after(line, WHEN).is_some() || after(line, GROUP).is_some() {
            return answer.split_at(at);
        }
        at += line.len();
    }
    (answer, "")
}

/// The numbers, the condition and the title of a `Step` line.
fn step(line: &str) -> Option<(Vec<usize>, Option<&str>, &str)> {
    let line = line.trim();
    let word = line.get(..STEP.len())?;
    if !word.eq_ignore_ascii_case(STEP) {
        return None;
    }
    let (about, title) = line[STEP.len()..].split_once(':')?;
    let (numbers, when) = match about.split_once(IF) {
        Some((numbers, when)) => (numbers, Some(when)),
        None => (about, None),
    };
    let numbers = numbers.split(|c: char| !c.is_ascii_digit());
    let numbers = numbers.filter_map(|number| number.parse().ok()).collect();
    Some((numbers, when, title))
}

/// The steps in `answer` about `nodes`. An item is in the first step that
/// names it. What names no item, and a text that [`sanitize`] refuses, are
/// left out: Ruvi shows the items of no step under a name of its own.
#[must_use]
pub fn steps_of(answer: &str, nodes: &[Node], secrets: &CanaryRegistry) -> Vec<Path> {
    let text = |text: &str, most| {
        let text = sanitize(text, secrets).ok()?;
        Some(clip(&text, most))
    };
    let mut paths: Vec<Path> = Vec::new();
    let mut open = None;
    let mut told = BTreeSet::new();
    let mut count = 0;
    for line in split(answer).1.lines() {
        let start = after(line, WHEN).map(|title| (title, false));
        if let Some((title, group)) = start.or_else(|| Some((after(line, GROUP)?, true))) {
            let title = text(title, MAX_WHEN_CHARS);
            let title = title.filter(|title| {
                !NOT_THE_AGENTS
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(title))
            });
            // The same one again goes on, since Ruvi takes each title once.
            open = title.and_then(|title| {
                let same = paths.iter().position(|path| path.title == title);
                if same.is_none() && paths.len() < MAX_PATHS {
                    let steps = Vec::new();
                    paths.push(Path {
                        title,
                        group,
                        steps,
                    });
                    return Some(paths.len() - 1);
                }
                same
            });
            continue;
        }
        let (Some(at), Some((numbers, when, title))) = (open, step(line)) else {
            continue;
        };
        let Some(title) = text(title, MAX_NODE_TITLE_CHARS).filter(|_| count < MAX_STEPS) else {
            continue;
        };
        let about = numbers.into_iter().filter_map(|number| {
            let node = nodes.get(number.checked_sub(1)?)?;
            (is_change(node) && told.insert(number)).then(|| node.id.clone())
        });
        let about: Vec<String> = about.collect();
        if !about.is_empty() {
            count += 1;
            paths[at].steps.push(Step {
                title,
                when: when.and_then(|when| text(when, MAX_WHEN_CHARS)),
                nodes: about,
            });
        }
    }
    paths.retain(|path| !path.steps.is_empty());
    paths
}

#[cfg(test)]
#[path = "steps_tests.rs"]
mod tests;
