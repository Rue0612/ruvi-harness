//! Two goals need `src/main.rs`, and the work of neither is lost (decision
//! `0040`): the second waits until the user accepts the first, and then its
//! work joins what the user has. The same goes for two tasks of one plan
//! (decision `0052`).

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use ruvi_harnessd::supervisor::Supervisor;
use ruvi_harnessd::worktrees::own::own_dir;
use serde_json::{Value, json};

use super::git::git;
use super::{BACKEND, Fixture, call};

/// The file both goals own, and what it starts with.
const BUSY: &str = "src/main.rs";
const MAIN: &str = "fn main() {\n    start();\n    end();\n}\n\n\
                    fn start() {\n    println!(\"start\");\n}\n\n\
                    fn end() {\n    println!(\"end\");\n}\n";
const MANIFEST: &str = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
/// The task of each goal, which is also the function it changes.
const FIRST: &str = "start";
const SECOND: &str = "end";
/// Longest a task may take: a build.
const LONGEST: Duration = Duration::from_secs(180);
const LOOK_EVERY: Duration = Duration::from_millis(50);

fn printed(task: &str) -> String {
    format!("println!(\"{task}\");")
}

/// What `task` has to print instead.
fn changed(task: &str) -> String {
    format!("println!(\"{task} changed\");")
}

/// Does the task as told, when it is one of these. Runs in the agent.
pub fn work(prompt: &str) -> Option<String> {
    let mut tasks = [FIRST, SECOND].into_iter();
    let task = tasks.find(|task| prompt.contains(&format!("Your task, `{task}`")))?;
    let code = std::fs::read_to_string(BUSY).unwrap();
    std::fs::write(BUSY, code.replace(&printed(task), &changed(task))).unwrap();
    Some("done".to_owned())
}

fn plan(task: &str) -> String {
    format!("goal = \"Change {task}\"\n{}", in_plan(task, ""))
}

/// `task` as a plan has it, after those in `after`.
fn in_plan(task: &str, after: &str) -> String {
    format!(
        r#"
[[task]]
id = "{task}"
goal = "Say that it changed"
size = "small"
owns = ["{BUSY}"]
after = [{after}]
[task.test]
file = "tests/{task}.rs"
name = "{task}_changed"
code = '''
#[test]
fn {task}_changed() {{
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_probe")).output().unwrap();
    assert!(String::from_utf8(run.stdout).unwrap().contains("{task} changed"));
}}
'''
"#
    )
}

/// The only task of each goal, the older goal first.
fn tasks(sup: &Supervisor) -> [Value; 2] {
    let list = call(sup, "agent/list", &Value::Null).unwrap();
    [0, 1].map(|at| {
        let goal = &list["goals"][at];
        assert_eq!(goal["paused"], Value::Null, "{goal}");
        goal["tasks"][0].clone()
    })
}

/// The two tasks of the only goal.
fn tasks_of_one(sup: &Supervisor) -> [Value; 2] {
    let list = call(sup, "agent/list", &Value::Null).unwrap();
    [0, 1].map(|at| list["goals"][0]["tasks"][at].clone())
}

/// Waits until the task at `at` of `look` needs a review, and answers it.
/// `each_time` sees both tasks meanwhile.
fn wait_for_review(
    look: impl Fn() -> [Value; 2],
    at: usize,
    each_time: impl Fn(&[Value; 2]),
) -> Value {
    let start = Instant::now();
    loop {
        let now = look();
        each_time(&now);
        if now[at]["state"] == "needs_review" {
            return now[at].clone();
        }
        assert!(start.elapsed() < LONGEST, "no review: {now:?}");
        std::thread::sleep(LOOK_EVERY);
    }
}

/// The busy file as `commit`, which an agent made, has it.
fn busy_file_at(fx: &Fixture, commit: &str) -> String {
    let mut show = Command::new("git");
    show.env("GIT_CONFIG_GLOBAL", "/dev/null");
    show.arg("-C").arg(own_dir(&fx.data, &fx.repo)).arg("show");
    let shown = show.arg(format!("{commit}:{BUSY}")).output().unwrap();
    assert!(shown.status.success(), "{shown:?}");
    String::from_utf8(shown.stdout).unwrap()
}

/// `current` with the work of the agent of `task` joined in.
fn joined(sup: &Supervisor, repo: &Path, task: &Value, current: &str) -> String {
    let review = json!({ "repoPath": repo, "id": task["agent"] });
    let review = call(sup, "review/prepare", &review).unwrap();
    let files = json!([{ "path": BUSY, "current": current }]);
    let join = json!({ "repoPath": repo, "id": task["agent"], "base": review["base"], "head": review["head"],
        "files": files });
    let answer = call(sup, "review/join", &join).unwrap();
    let file = &answer["results"][0];
    assert_eq!(file["outcome"], "joined", "{answer}");
    file["text"].as_str().unwrap().to_owned()
}

/// A project with only the busy file. The daemon keeps its data in `data`.
fn project(data: &'static str) -> Fixture {
    let fx = Fixture::at("crate", data);
    std::fs::create_dir(fx.repo.join("src")).unwrap();
    std::fs::write(fx.repo.join("Cargo.toml"), MANIFEST).unwrap();
    std::fs::write(fx.repo.join(BUSY), MAIN).unwrap();
    git(&fx.repo, &["add", "."]);
    git(&fx.repo, &["commit", "-q", "-m", "crate"]);
    fx
}

/// What the file is with the work of both.
fn with_both() -> String {
    MAIN.replace(&printed(FIRST), &changed(FIRST))
        .replace(&printed(SECOND), &changed(SECOND))
}

pub fn two_goals_need_one_file_and_neither_is_lost() {
    let fx = project("queue-data");
    // There is place for both agents, so only the file makes one wait.
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    for task in [FIRST, SECOND] {
        let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan(task) });
        call(&sup, "team/start", &start).unwrap();
    }
    let first = wait_for_review(
        || tasks(&sup),
        0,
        |[_, second]| {
            assert_eq!(second["state"], "next", "{second}");
            assert_eq!(second["agent"], Value::Null, "{second}");
            let first = json!([{ "goal": "goal-1", "name": "Change start" }]);
            assert_eq!(second["waitsFor"], first, "{second}");
        },
    );

    // The user accepts it and does not commit.
    let mine = joined(&sup, &fx.repo, &first, MAIN);
    std::fs::write(fx.repo.join(BUSY), &mine).unwrap();
    let accept = json!({ "goal": "goal-1", "task": FIRST });
    call(&sup, "team/accept", &accept).unwrap();

    let second = wait_for_review(|| tasks(&sup), 1, |_| {});
    let both = joined(&sup, &fx.repo, &second, &mine);
    assert_eq!(both, with_both());
    println!("test two_goals_need_one_file_and_neither_is_lost ... ok");
}

pub fn two_tasks_of_a_plan_change_one_file_in_turn() {
    let fx = project("in-turn-data");
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let after = format!("\"{FIRST}\"");
    let plan = [in_plan(FIRST, ""), in_plan(SECOND, &after)].concat();
    let plan = format!("goal = \"Change both\"\n{plan}");
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan });
    call(&sup, "team/start", &start).unwrap();
    let look = || tasks_of_one(&sup);
    let first = wait_for_review(look, 0, |[_, second]| {
        assert_eq!(second["state"], "waiting", "{second}");
        assert_eq!(second["agent"], Value::Null, "{second}");
    });

    // The user accepts it and does not commit.
    let mine = joined(&sup, &fx.repo, &first, MAIN);
    std::fs::write(fx.repo.join(BUSY), &mine).unwrap();
    let accept = json!({ "goal": "goal-1", "task": FIRST });
    call(&sup, "team/accept", &accept).unwrap();

    // The second agent already had the accepted work.
    let second = wait_for_review(look, 1, |_| {});
    let review = json!({ "repoPath": fx.repo, "id": second["agent"] });
    let review = call(&sup, "review/prepare", &review).unwrap();
    let head = review["head"].as_str().unwrap();
    assert_eq!(busy_file_at(&fx, head), with_both());
    assert_eq!(joined(&sup, &fx.repo, &second, &mine), with_both());
    println!("test two_tasks_of_a_plan_change_one_file_in_turn ... ok");
}
