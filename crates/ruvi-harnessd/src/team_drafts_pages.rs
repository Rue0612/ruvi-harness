//! What the pages of a plan are, and the hash of each: it changes with
//! anything the page shows.

use collective::plan::{Contract, Plan, Task};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::hidden_chars::{show_hidden, show_hidden_lines};
use crate::review::hex;

pub(in crate::team_goals) fn text_hash(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// Changes with anything on the page of the whole plan.
pub(super) fn goal_hash(plan: &Plan) -> String {
    let who = |c: &Contract| {
        let has = |names: &[String]| names.contains(&c.name);
        let tasks = || plan.tasks.iter();
        let by = tasks().filter(|t| has(&t.provides)).map(|t| &t.id);
        let used = tasks().filter(|t| has(&t.needs)).map(|t| &t.id);
        json!([by.collect::<Vec<_>>(), used.collect::<Vec<_>>()])
    };
    let who: Vec<Value> = plan.contracts.iter().map(who).collect();
    let spans = plan.spans();
    let page = json!([plan.goal, plan.conventions, plan.contracts, who, spans]);
    text_hash(&page.to_string())
}

/// Changes with anything on the page of `task`.
pub(super) fn task_hash(plan: &Plan, task: &Task) -> String {
    let named = |c: &&Contract| task.provides.contains(&c.name) || task.needs.contains(&c.name);
    let contracts = plan.contracts.iter().filter(named);
    let contracts = contracts.map(|c| {
        let by = plan.tasks.iter().find(|t| t.provides.contains(&c.name));
        json!([c, by.map(|t| &t.id)])
    });
    let page = json!([task, contracts.collect::<Vec<_>>()]);
    text_hash(&page.to_string())
}

/// The whole plan for its pages, with hidden characters made visible.
pub(super) fn plan_json(plan: &Plan) -> Value {
    let spans = plan.spans();
    let contracts = plan.contracts.iter().map(|c| {
        json!({
            "name": c.name,
            "item": c.item,
            "signature": show_hidden_lines(&c.signature),
        })
    });
    let tasks = plan.tasks.iter().map(|task| {
        json!({
            "id": task.id,
            "goal": show_hidden(&task.goal),
            "size": task.size,
            "owns": task.owns,
            "provides": task.provides,
            "needs": task.needs,
            "after": task.after,
            "test": {
                "file": task.test.file,
                "name": task.test.name,
                "code": show_hidden_lines(&task.test.code),
            },
            "span": spans.get(task.id.as_str()),
        })
    });
    json!({
        "goal": show_hidden(&plan.goal),
        "conventions": plan.conventions.iter().map(|c| show_hidden(c)).collect::<Vec<_>>(),
        "contracts": contracts.collect::<Vec<_>>(),
        "tasks": tasks.collect::<Vec<_>>(),
        "atOnce": plan.shape().at_once,
    })
}
