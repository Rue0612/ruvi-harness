//! The keys of a review's map that check it (harness decision `0135`), and
//! what they found, on the boxes of the map. Each runs in the background, once
//! at a time.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use ruvi_harnessd::walkthrough::{FIND_ACTION_ID, MUTATE_ACTION_ID};
use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::chat::Target;
use crate::review_heads::lock;
use crate::review_mutants;
use crate::review_search::{self, Problems};
use crate::review_stop::{new_run, stop};

/// A map's boxes, by id.
pub(crate) type Nodes = BTreeMap<String, Value>;

/// The agent's work that a map shows.
#[derive(Clone)]
pub(crate) struct Reviewed {
    pub target: Target,
    pub base: String,
    pub head: String,
}

impl Reviewed {
    /// The parameters that name it to the daemon.
    pub(crate) fn params(&self) -> Value {
        json!({
            "repoPath": self.target.project_root,
            "id": self.target.id,
            "base": self.base,
            "head": self.head,
        })
    }
}

/// A check that runs.
struct Running {
    /// Its key.
    id: &'static str,
    /// Its name to the daemon, which stops its tests by it.
    run: String,
}

/// One open map.
pub(crate) struct Checked {
    work: Reviewed,
    /// Its boxes, without what the checks found.
    nodes: Nodes,
    /// Its keys and its filters, as it opened.
    actions: Vec<Value>,
    filters: Vec<Value>,
    /// What else the map offers now.
    other: Option<Value>,
    running: Vec<Running>,
    /// What the last mutation run answered.
    pub mutants: Option<Value>,
    pub problems: Problems,
}

impl Checked {
    fn runs(&self, id: &str) -> bool {
        self.running.iter().any(|running| running.id == id)
    }

    /// The boxes that a check says something of, with it.
    fn found(&self) -> Nodes {
        let mut found = Nodes::new();
        if let Some(answer) = &self.mutants {
            review_mutants::add_to(answer, &self.nodes, &mut found);
        }
        self.problems.add_to(&self.nodes, &mut found);
        found
    }

    /// The keys, with what the bar says of each now.
    fn keys(&self) -> Vec<Value> {
        let key = |action: &Value| {
            let mut action = action.clone();
            let id = action["id"].as_str().unwrap_or_default();
            let runs = self.runs(id);
            let hint = match id {
                MUTATE_ACTION_ID => review_mutants::hint(runs, self.mutants.as_ref()).to_owned(),
                FIND_ACTION_ID => self.problems.hint(runs),
                _ => return action,
            };
            action["hint"] = json!(hint);
            action
        };
        self.actions
            .iter()
            .map(key)
            .chain(self.other.clone())
            .collect()
    }
}

/// The open maps that have such keys, by flow id.
#[derive(Clone, Default)]
pub(crate) struct Checks(Arc<Mutex<HashMap<String, Checked>>>);

impl Checks {
    /// Remembers the map `opened` with id `flow`, when it has keys.
    pub(crate) fn opened(
        &self,
        flow: &Value,
        target: &Target,
        (base, head): (&str, &str),
        opened: &Value,
    ) {
        let list = |field: &str| opened[field].as_array().cloned().unwrap_or_default();
        let actions = list("actions");
        if actions.is_empty() {
            return;
        }
        let checked = Checked {
            work: Reviewed {
                target: target.clone(),
                base: base.to_owned(),
                head: head.to_owned(),
            },
            nodes: list("nodes").iter().filter_map(by_id).collect(),
            actions,
            filters: list("filters"),
            other: None,
            running: Vec::new(),
            mutants: None,
            problems: Problems::default(),
        };
        lock(&self.0).insert(flow.to_string(), checked);
    }

    /// The map `flow` is about to show `nodes`. Returns them with what the
    /// checks found.
    pub(crate) fn changed(&self, flow: &Value, nodes: Vec<Value>) -> Vec<Value> {
        let mut open = lock(&self.0);
        let Some(open) = open.get_mut(&flow.to_string()) else {
            return nodes;
        };
        open.nodes.extend(nodes.iter().filter_map(by_id));
        let mut found = open.found();
        let with_found = |node: Value| {
            let id = node["id"].as_str().unwrap_or_default();
            found.remove(id).unwrap_or(node)
        };
        nodes.into_iter().map(with_found).collect()
    }

    /// Everything the map `flow` offers once it also offers `other`, or
    /// nothing else: an update replaces all the actions of a map.
    pub(crate) fn offering(&self, flow: &Value, mut other: Option<Value>) -> Value {
        if let Some(other) = &mut other {
            let label = other["label"].as_str().unwrap_or_default();
            other["hint"] = json!(label.to_lowercase());
        }
        match lock(&self.0).get_mut(&flow.to_string()) {
            Some(open) => {
                open.other = other;
                json!(open.keys())
            }
            None => json!(other.into_iter().collect::<Vec<_>>()),
        }
    }

    /// `ui/flow/closed`: the tests of a check have nowhere to show what they
    /// find then.
    pub(crate) fn closed(&self, params: &Value) {
        let closed = lock(&self.0).remove(&params["flow"].to_string());
        let Some(closed) = closed else { return };
        for running in &closed.running {
            stop(&closed.work.target, &running.run);
        }
    }

    /// `ui/flow/action`: starts the check that the key names, unless it
    /// already runs on this map.
    pub(crate) fn action(&self, host: &Host, params: &Value) {
        let known = [MUTATE_ACTION_ID, FIND_ACTION_ID];
        let Some(id) = known.into_iter().find(|id| params["action"] == *id) else {
            return;
        };
        let flow = params["flow"].clone();
        let run = new_run();
        let work = {
            let mut open = lock(&self.0);
            let Some(open) = open.get_mut(&flow.to_string()) else {
                return;
            };
            if open.runs(id) {
                return;
            }
            let run = run.clone();
            open.running.push(Running { id, run });
            open.work.clone()
        };
        let map = OpenMap {
            checks: self.clone(),
            host: host.clone(),
            flow,
            run,
        };
        tokio::spawn(async move {
            if id == MUTATE_ACTION_ID {
                review_mutants::run(&map, &work).await;
            } else {
                review_search::run(&map, &work).await;
            }
            map.show(|open| open.running.retain(|running| running.id != id))
                .await;
        });
    }

    /// Changes the map `flow`. Returns the update that shows it, or `None`
    /// when the map was closed.
    fn change(&self, flow: &Value, change: impl FnOnce(&mut Checked)) -> Option<Value> {
        let mut open = lock(&self.0);
        let open = open.get_mut(&flow.to_string())?;
        // A box that a check said something of before may lose it.
        let before = open.found();
        change(open);
        let plain = before.into_keys().filter_map(|id| {
            let node = open.nodes.get(&id)?.clone();
            Some((id, node))
        });
        let mut nodes: Nodes = plain.collect();
        nodes.extend(open.found());
        let mut filters = open.filters.clone();
        filters.extend(open.problems.filter());
        Some(json!({
            "flow": flow,
            "upsertNodes": nodes.into_values().collect::<Vec<_>>(),
            "actions": open.keys(),
            "filters": filters,
        }))
    }
}

/// An open map, for the check that runs on it.
pub(crate) struct OpenMap {
    pub checks: Checks,
    pub host: Host,
    pub flow: Value,
    /// The name of the check's run to the daemon.
    pub run: String,
}

impl OpenMap {
    /// Changes the map and shows it.
    pub(crate) async fn show(&self, change: impl FnOnce(&mut Checked) + Send) {
        let Some(update) = self.checks.change(&self.flow, change) else {
            return;
        };
        // The map may be closed by now; nothing else to tell.
        let _ = self
            .host
            .request::<_, Value>(methods::UI_FLOW_UPDATE, &update)
            .await;
    }

    /// What `look` says of the map, while it is open.
    pub(crate) fn look<T>(&self, look: impl FnOnce(&Checked) -> T) -> Option<T> {
        lock(&self.checks.0).get(&self.flow.to_string()).map(look)
    }
}

fn by_id(node: &Value) -> Option<(String, Value)> {
    Some((node["id"].as_str()?.to_owned(), node.clone()))
}

/// The box `id` in `found`, taken from `nodes` when no check changed it yet.
pub(crate) fn box_of<'a>(id: &str, nodes: &Nodes, found: &'a mut Nodes) -> Option<&'a mut Value> {
    if !found.contains_key(id) {
        found.insert(id.to_owned(), nodes.get(id)?.clone());
    }
    found.get_mut(id)
}

/// Adds `text` to the second line of the box `node`, when it has one.
pub(crate) fn add_to_line(node: &mut Value, text: &str, style: &str) {
    let line = node.pointer_mut("/card/lines/0");
    if let Some(line) = line.and_then(Value::as_array_mut) {
        line.push(json!({ "text": text, "style": style }));
    }
}

/// Has the filter of `tag` show the box `node`.
pub(crate) fn add_tag(node: &mut Value, tag: &str) {
    if let Some(tags) = node["tags"].as_array_mut()
        && !tags.iter().any(|t| t == tag)
    {
        tags.push(json!(tag));
    }
}

#[cfg(test)]
#[path = "review_checks_tests.rs"]
mod tests;
