//! Looking for problems with another AI from the review map
//! (`docs/reviewer-design.md` §4): the key "Find problems" asks which one,
//! with the tokens and the sites, and only then spends. What it says goes on
//! the boxes it is about. It accepts and rejects nothing.

use ruvi_harnessd::search::MAX_FINDINGS;
use ruvi_harnessd::spend_format::format_tokens;
use ruvi_harnessd::walkthrough::{FIND_HINT, SUMMARY_NODE_ID};
use ruvi_plugin_sdk::protocol::{
    ConfirmChoice, ConfirmKind, UiConfirmParams, UiConfirmResult, methods,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chat_output::{clean, turn_spend};
use crate::daemon::DaemonClient;
use crate::review_checks::{Nodes, OpenMap, Reviewed, add_tag, add_to_line, box_of};
use crate::review_findings::{Finding, Outcome, take_proofs};
use crate::review_mutants::add_fact;
use crate::review_words::with_found;

/// Daemon methods: what a search would read, the search, and running the
/// tests of what it found.
const SEARCH_PLAN: &str = "review/search_plan";
const SEARCH: &str = "review/search";
const PROVE: &str = "review/prove";
/// What the bar says of the key while the AI reads.
const RUNNING_HINT: &str = "looking for problems…";
/// The same while the harness runs the tests of what was found.
const PROVING_HINT: &str = "testing what the AI found…";
/// The same after a search that failed, whose reason is on the first box.
const FAILED_HINT: &str = "find problems (failed: see the first box)";
/// What the first box says when tests of problems could not run, before why.
const NOT_RUN: &str = "Tests of problems did not run";
/// The style of what the first box says of problems in no box.
const MORE_STYLE: &str = "warn";
/// The kind and the tag of a box with a proven problem.
const RISK: &str = "risk";
/// Tag of those boxes, and the filter of the map that shows them.
const AI_TAG: &str = "ai";
/// The answer that spends nothing.
const NOT_NOW: &str = "no";
/// Most answers a question of Ruvi takes, and the longest one, in characters.
const MAX_CHOICES: usize = 9;
const MAX_LABEL_CHARS: usize = 80;

/// What the searches on one map found.
#[derive(Clone, Debug, Default)]
pub(crate) struct Problems {
    found: Vec<Finding>,
    /// What each search says of itself.
    notes: Vec<String>,
    /// How many parts of the change were read, of how many.
    read: usize,
    total: usize,
    /// The harness runs the tests of what was found.
    proving: bool,
    /// Why the last search failed, if it did.
    failed: Option<String>,
}

/// An AI that can look, as an answer to the question.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reader {
    agent: String,
    model: Option<String>,
    label: String,
}

impl Reader {
    fn name(&self) -> String {
        match &self.model {
            Some(model) => format!("{} · {model}", self.agent),
            None => self.agent.clone(),
        }
    }
}

/// Asks which AI looks at `work`, and shows on `map` what it says.
pub(crate) async fn run(map: &OpenMap, work: &Reviewed) {
    let from = map.look(|open| open.problems.next()).unwrap_or(0);
    let mut params = work.params();
    params["from"] = json!(from);
    let plan = match call(work, SEARCH_PLAN, params.clone()).await {
        Ok(plan) => plan,
        Err(why) => return map.show(|open| open.problems.fail(&why)).await,
    };
    let readers = readers(&plan);
    if plan["read"] == 0 || readers.is_empty() {
        let why = nothing_to_ask(&plan);
        return map.show(|open| open.problems.fail(why)).await;
    }
    let question = question(&plan, &readers, from);
    let answer = map
        .host
        .request::<_, UiConfirmResult>(methods::UI_CONFIRM, &question);
    let choice = answer.await.ok().and_then(|answer| answer.choice);
    let Some(reader) = choice.and_then(|at| readers.get(at.parse::<usize>().ok()?).cloned()) else {
        return;
    };
    map.show(|_| ()).await;
    params["agent"] = json!(reader.agent);
    params["model"] = json!(reader.model);
    let answer = call(work, SEARCH, params).await;
    map.show(|open| match answer {
        Ok(answer) => open.problems.add(&reader, &answer, &plan["secret"]),
        Err(why) => open.problems.fail(&why),
    })
    .await;
    prove(map, work).await;
}

/// Runs the tests of what was found on `map`, and shows what they said.
async fn prove(map: &OpenMap, work: &Reviewed) {
    let untested = map.look(|open| open.problems.untested());
    let Some(tested) = untested.filter(|tests| !tests.is_empty()) else {
        return;
    };
    let mut params = work.params();
    params["run"] = json!(map.run);
    map.show(|open| open.problems.start_proving()).await;
    // Those of a search whose tests could not run come again with the next.
    for tested in tested.chunks(MAX_FINDINGS) {
        params["tests"] = tested.iter().map(Finding::to_test).collect();
        let answer = call(work, PROVE, params.clone()).await;
        let ran = answer.is_ok();
        map.show(|open| open.problems.proven(tested, answer)).await;
        if !ran {
            break;
        }
    }
    map.show(|open| open.problems.proving = false).await;
}

async fn call(work: &Reviewed, method: &'static str, params: Value) -> Result<Value, String> {
    let socket = work.target.socket.clone();
    let call = move || DaemonClient::new(socket).call(method, &params);
    match tokio::task::spawn_blocking(call).await {
        Ok(answer) => answer.map_err(|err| err.to_string()),
        Err(err) => Err(err.to_string()),
    }
}

/// Why there is no question.
fn nothing_to_ask(plan: &Value) -> &'static str {
    if plan["secret"].as_u64().is_some_and(|n| n > 0) {
        "what changed looks like it holds a secret, so no AI reads it"
    } else if plan["read"] == 0 {
        "only tests, documents or moved code changed"
    } else {
        "no agent in config.toml can look"
    }
}

/// The AIs of `plan` that fit in a question: first one of each agent, so none
/// is missing, then the other models.
fn readers(plan: &Value) -> Vec<Reader> {
    let agents = plan["agents"].as_array().into_iter().flatten();
    let mut ranked: Vec<(usize, Reader)> = agents
        .flat_map(|agent| {
            let id = agent["id"].as_str().unwrap_or_default();
            let sites = agent["sites"].as_array().into_iter().flatten();
            let sites: Vec<&str> = sites.filter_map(Value::as_str).collect();
            let models = agent["models"].as_array().into_iter().flatten();
            let mut models: Vec<Option<&str>> = models.map(|m| m["id"].as_str()).collect();
            if models.is_empty() {
                models.push(None);
            }
            let reader = move |(rank, model): (usize, Option<&str>)| {
                let mut reader = Reader {
                    agent: id.to_owned(),
                    model: model.map(ToOwned::to_owned),
                    label: String::new(),
                };
                let wrote = agent["wrote"] == true
                    && (model.is_none() || agent["wroteWith"].as_str() == model);
                let wrote = if wrote { " · wrote these changes" } else { "" };
                let label = format!("{}{wrote} · {}", reader.name(), sites.join(", "));
                reader.label = clip(&clean(&label));
                (rank, reader)
            };
            models
                .into_iter()
                .enumerate()
                .map(reader)
                .collect::<Vec<_>>()
        })
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    let readers = ranked.into_iter().map(|(_, reader)| reader);
    readers.take(MAX_CHOICES - 1).collect()
}

fn clip(label: &str) -> String {
    ruvi_harnessd::walkthrough::clip(label, MAX_LABEL_CHARS)
}

/// The question before anything is spent. "Not now" is the answer of a stray
/// key.
fn question(plan: &Value, readers: &[Reader], from: usize) -> UiConfirmParams {
    let number = |field: &str| plan[field].as_u64().unwrap_or_default();
    let (read, total) = (number("read"), number("total"));
    let what = match (read, from) {
        (1, 0) if total == 1 => "It reads this change".to_owned(),
        (_, 0) if read == total => format!("It reads these {total} changes"),
        (_, 0) => format!("It reads the {read} riskiest of {total} changes"),
        _ => format!("It reads {read} more of {total} changes"),
    };
    let tokens = format_tokens(number("tokens"));
    let mut message = format!(
        "{what} and looks for mistakes.\nIt can't accept, reject or change code.\n\n\
         Reads about {tokens} tokens, plus its own instructions and its answer.\n\
         The changed code and your request go to the company of the AI you pick."
    );
    let secret = number("secret");
    if secret > 0 {
        message.push_str("\n\n");
        message.push_str(&left_out(secret));
    }
    let choice = |id: String, label: &str| ConfirmChoice {
        id,
        label: label.to_owned(),
        shortcut: None,
    };
    let readers = readers.iter().enumerate();
    let readers = readers.map(|(at, reader)| choice(at.to_string(), &reader.label));
    UiConfirmParams {
        title: "Which AI looks for problems?".to_owned(),
        message,
        choices: std::iter::once(choice(NOT_NOW.to_owned(), "Not now"))
            .chain(readers)
            .collect(),
        cancel_id: Some(NOT_NOW.to_owned()),
        default_id: Some(NOT_NOW.to_owned()),
        approve_id: None,
        chat: None,
        kind: ConfirmKind::Caution,
    }
}

fn left_out(secret: u64) -> String {
    let parts = if secret == 1 {
        "part looks"
    } else {
        "parts look"
    };
    format!("{secret} {parts} like a secret and isn't sent.")
}

impl Problems {
    /// How many parts of the change the next search skips: those that were
    /// read, until all were.
    fn next(&self) -> usize {
        if self.read < self.total { self.read } else { 0 }
    }

    fn fail(&mut self, why: &str) {
        let why = clean(why);
        let why = why.trim_end_matches('.');
        self.failed = Some(format!("No AI looked for problems: {why}."));
    }

    /// Takes the `answer` of `reader`, who wasn't sent `secret` parts.
    fn add(&mut self, reader: &Reader, answer: &Value, secret: &Value) {
        self.failed = None;
        let by = reader.name();
        let found = answer["findings"].as_array().into_iter().flatten();
        let found = found.filter_map(|finding| Finding::deserialize(finding).ok());
        let mut count = 0;
        for finding in found {
            count += 1;
            let finding = Finding {
                by: by.clone(),
                ..finding
            };
            if !self.found.iter().any(|other| other.same(&finding)) {
                self.found.push(finding);
            }
        }
        let number = |field: &str| answer[field].as_u64().unwrap_or_default();
        self.read = usize::try_from(number("read")).unwrap_or(usize::MAX);
        self.total = usize::try_from(number("total")).unwrap_or(usize::MAX);
        let mut note = format!("{by} read {} of {} changes", self.read, self.total);
        if count == 0 {
            note.push_str(" and found nothing, which proves nothing");
        }
        if let Some(spend) = turn_spend(&answer["turnUsage"]) {
            note.push_str(" · ");
            note.push_str(&spend);
        }
        note.push('.');
        let secret = secret.as_u64().filter(|n| *n > 0);
        if let Some(more) = secret.map(left_out) {
            note.push(' ');
            note.push_str(&more);
        }
        self.notes.retain(|other| *other != note);
        self.notes.push(note);
    }

    /// The problems whose test did not run yet.
    fn untested(&self) -> Vec<Finding> {
        let untested = |f: &&Finding| f.test.is_some() && f.proof.is_none();
        self.found.iter().filter(untested).cloned().collect()
    }

    /// The tests run again, so what stopped them before is no longer true.
    fn start_proving(&mut self) {
        self.proving = true;
        self.notes.retain(|note| !note.starts_with(NOT_RUN));
    }

    /// Takes what the harness saw when it ran the tests of `tested`. One whose
    /// own test passes shows no problem, so it goes, and is counted.
    fn proven(&mut self, tested: &[Finding], answer: Result<Value, String>) {
        let answer = answer.unwrap_or_else(|why| json!({ "errors": [why] }));
        take_proofs(&mut self.found, tested, &answer);
        let before = self.found.len();
        self.found.retain(|f| f.outcome() != Outcome::Passes);
        let gone = before - self.found.len();
        if gone > 0 {
            let note = "left out: the test that the AI wrote for it passes.";
            self.notes.push(format!("{gone} {note}"));
        }
        if let Some(why) = answer["errors"][0].as_str() {
            let why = clean(why);
            let why = why.trim_end_matches('.');
            let note = format!("{NOT_RUN}: {why}.");
            if !self.notes.contains(&note) {
                self.notes.push(note);
            }
        }
    }

    /// What the bar says of the key, now or while it `runs`.
    pub(crate) fn hint(&self, runs: bool) -> String {
        if runs && self.proving {
            PROVING_HINT.to_owned()
        } else if runs {
            RUNNING_HINT.to_owned()
        } else if self.failed.is_some() {
            FAILED_HINT.to_owned()
        } else if self.next() > 0 {
            format!("{FIND_HINT} in the other {}", self.total - self.read)
        } else {
            FIND_HINT.to_owned()
        }
    }

    /// The filter that shows only the boxes with something found.
    pub(crate) fn filter(&self) -> Option<Value> {
        let label = format!("AI found {}", self.found.len());
        let filter = json!({ "id": AI_TAG, "label": label, "style": "warn" });
        (!self.found.is_empty()).then_some(filter)
    }

    /// Puts what was found on the boxes it is about. What no box is about goes
    /// on the first one, with what the searches say of themselves.
    pub(crate) fn add_to(&self, nodes: &Nodes, found: &mut Nodes) {
        let place = |finding: &Finding| {
            let of_file = format!("file:{}", finding.path);
            let own = finding.node.clone().filter(|id| nodes.contains_key(id));
            own.or_else(|| nodes.contains_key(&of_file).then_some(of_file))
        };
        let mut by_box = std::collections::BTreeMap::<Option<String>, Vec<&Finding>>::new();
        for finding in &self.found {
            by_box.entry(place(finding)).or_default().push(finding);
        }
        if let Some(first) = box_of(SUMMARY_NODE_ID, nodes, found) {
            for note in self.notes.iter().chain(&self.failed) {
                add_fact(first, note);
            }
        }
        for (id, findings) in by_box {
            let inside = id.is_some();
            let id = id.as_deref().unwrap_or(SUMMARY_NODE_ID);
            let Some(node) = box_of(id, nodes, found) else {
                continue;
            };
            let lines = findings.iter().map(|finding| finding.said(inside));
            let lines = lines.collect::<Vec<_>>().join("\n");
            node["body"] = json!(with_found(
                node["body"].as_str().unwrap_or_default(),
                &lines
            ));
            for fact in findings.iter().filter_map(|finding| finding.fact()) {
                add_fact(node, &fact);
            }
            add_tag(node, AI_TAG);
            let strongest = findings.iter().map(|finding| finding.outcome()).min();
            let strongest = strongest.unwrap_or(Outcome::Unproven);
            if inside {
                let (mark, style) = strongest.mark();
                add_to_line(node, mark, style);
            } else {
                let more = format!(" · AI: {} more", findings.len());
                add_to_line(node, &more, MORE_STYLE);
            }
            if inside && strongest == Outcome::FailsNow {
                node["kind"] = json!(RISK);
                add_tag(node, RISK);
            }
        }
    }
}

#[cfg(test)]
impl Problems {
    /// One problem in the box `node`.
    pub(crate) fn example(node: &str) -> Self {
        let finding = Finding {
            node: Some(node.to_owned()),
            path: "a.rs".to_owned(),
            line: 1,
            text: "Wrong.".to_owned(),
            by: "smart".to_owned(),
            test: None,
            proof: None,
        };
        Self {
            found: vec![finding],
            ..Self::default()
        }
    }
}

#[cfg(test)]
#[path = "review_search_tests.rs"]
mod tests;
