//! Works of two goals that pass alone and fail together (decision `0048`):
//! both cards say it and no agent goes back. Once the user accepts one, the
//! agent of the other gets that code when they ask it for a change.

use std::time::{Duration, Instant};

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::git::git;
use super::team::{FAILED_PROMPT_START, MANIFEST, wait_for_no_agent};
use super::{BACKEND, Fixture, call};

const BASE: &str = "src/base.rs";
const TOTAL: &str = "src/total.rs";
const ONE: &str = "pub fn base() -> u32 {\n    1\n}\n";
const TWO: &str = "pub fn base() -> u32 {\n    2\n}\n";
/// Adds `more` to what `base` answers.
fn total(more: u32) -> String {
    format!("pub fn total() -> u32 {{\n    crate::base::base() + {more}\n}}\n")
}
/// The task of each goal, which is also the function it changes: `base` has to
/// be 2, and `total` 3. With `base` still 1, that takes one more than after.
const TASKS: [(&str, &str, u32); 2] = [("base", BASE, 2), ("total", TOTAL, 3)];
/// What the user asks once `base` is accepted.
pub const FIX_PROMPT: &str = "clash: make it work with the new base";
/// Longest a step may take: some builds.
const LONGEST: Duration = Duration::from_secs(180);
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Does what `prompt` says, when it is of this test. Runs in the agent.
pub fn work(prompt: &str) -> Option<String> {
    if prompt.contains(FIX_PROMPT) {
        assert_eq!(std::fs::read_to_string(BASE).unwrap(), TWO, "accepted");
        std::fs::write(TOTAL, total(1)).unwrap();
        return Some("done".to_owned());
    }
    assert!(!prompt.starts_with(FAILED_PROMPT_START) || !prompt.contains("total_is"));
    let has = |task: &str| prompt.contains(&format!("Your task, `{task}`"));
    if has("base") {
        std::fs::write(BASE, TWO).unwrap();
    } else if has("total") {
        std::fs::write(TOTAL, total(2)).unwrap();
    } else {
        return None;
    }
    Some("done".to_owned())
}

fn plan((task, file, answer): (&str, &str, u32)) -> String {
    format!(
        r#"
goal = "Change {task}"
[[task]]
id = "{task}"
goal = "Make it {answer}"
size = "small"
owns = ["{file}"]
[task.test]
file = "tests/{task}.rs"
name = "{task}_is_{answer}"
code = '''
#[test]
fn {task}_is_{answer}() {{
    assert_eq!(probe::{task}::{task}(), {answer});
}}
'''
"#
    )
}

/// Waits until the only task of each goal, the older one first, looks
/// `right`.
fn wait_until(sup: &Supervisor, right: impl Fn(&[Value; 2]) -> bool) -> [Value; 2] {
    let start = Instant::now();
    loop {
        let list = call(sup, "agent/list", &Value::Null).unwrap();
        let tasks = [0, 1].map(|at| list["goals"][at]["tasks"][0].clone());
        if right(&tasks) {
            return tasks;
        }
        assert!(start.elapsed() < LONGEST, "{list}");
        std::thread::sleep(LOOK_EVERY);
    }
}

fn clash(id: &str, task: &str) -> Value {
    json!([{ "goal": id, "name": format!("Change {task}"), "task": task, "why": "fails" }])
}

pub fn works_that_fail_together_are_told_and_can_be_fixed() {
    let fx = Fixture::at("crate", "clash-data");
    std::fs::create_dir(fx.repo.join("src")).unwrap();
    for (path, text) in [
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod base;\npub mod total;\n"),
        (BASE, ONE),
        (TOTAL, &total(0)),
    ] {
        std::fs::write(fx.repo.join(path), text).unwrap();
    }
    git(&fx.repo, &["add", "."]);
    git(&fx.repo, &["commit", "-q", "-m", "crate"]);
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    for task in TASKS {
        let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan(task) });
        call(&sup, "team/start", &start).unwrap();
    }

    // Each passes alone, and nobody goes back.
    let both = wait_until(&sup, |tasks| {
        tasks.iter().all(|task| task["clashes"] != json!([]))
    });
    assert_eq!(both[0]["clashes"], clash("goal-2", "total"));
    assert_eq!(both[1]["clashes"], clash("goal-1", "base"));
    for task in &both {
        assert_eq!(task["state"], "needs_review", "{task}");
        assert_eq!(task["closed"], json!([]), "{task}");
    }
    wait_for_no_agent(&sup);

    // The user accepts the first one. The other card goes on saying it.
    std::fs::write(fx.repo.join(BASE), TWO).unwrap();
    let accept = json!({ "goal": "goal-1", "task": "base" });
    call(&sup, "team/accept", &accept).unwrap();
    let [_, other] = wait_until(&sup, |_| true);
    assert_eq!(other["clashes"], clash("goal-1", "base"));

    // Its agent has that code when it opens again, or its test would fail.
    let ask = json!({ "goal": "goal-2", "task": "total", "prompt": FIX_PROMPT });
    call(&sup, "team/answer", &ask).unwrap();
    let [_, fixed] = wait_until(&sup, |[_, task]| {
        task["state"] == "needs_review" && task["clashes"] == json!([])
    });
    assert_eq!(fixed["agent"], other["agent"]);
    assert_eq!(fixed["closed"], json!([]));
    println!("test works_that_fail_together_are_told_and_can_be_fixed ... ok");
}
