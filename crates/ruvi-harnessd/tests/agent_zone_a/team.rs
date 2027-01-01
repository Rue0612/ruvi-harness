//! A team end to end (decision `0032`): tasks wait for a place and for each
//! other, a stuck one gets a new agent and then waits for the user, and the
//! agent that did a task comes back to answer its review.

use std::path::Path;
use std::time::{Duration, Instant};

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::explain::assert_unavailable;
use super::git::git;
use super::team_asks::is_answer;
use super::team_clash::FIX_PROMPT;
use super::team_decide::{a_stuck_task_gets_the_users_text, another_agent_takes_over};
use super::{BACKEND, Fixture, call};

/// How the first message of a team's agent starts.
pub const TEAM_PROMPT_START: &str = "You are one agent of a team.";
/// How the harness starts to say that the test failed.
pub const FAILED_PROMPT_START: &str = "The test `";
/// How the harness starts to tell an agent that its turn was cut.
pub const CUT_PROMPT_START: &str = "Your last turn was cut short.";
/// What the user asks in the review.
const REVIEW_PROMPT: &str = "review: add a comment";
/// The task that is right at the second try, the one after it, and the one
/// that never is.
pub const FIRST: &str = "first";
const AFTER: &str = "after";
pub const NEVER: &str = "never";
/// Where the fake agent keeps which task it has.
const TASK_FILE: &str = "task-name";
/// A token only the tests' code has.
pub const SECRET: &str = "secret_of_the_test";
pub const MANIFEST: &str = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
/// Longest any step of the team may take: some builds.
const LONGEST: Duration = Duration::from_secs(180);
pub const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Whether a team's agent got `prompt`.
pub fn is_team_prompt(prompt: &str) -> bool {
    prompt.starts_with(TEAM_PROMPT_START)
        || prompt.starts_with(FAILED_PROMPT_START)
        || prompt.starts_with(CUT_PROMPT_START)
        || prompt == REVIEW_PROMPT
        || prompt.contains(FIX_PROMPT)
        || is_answer(prompt)
}

/// Does the task as told. Runs in the agent.
pub fn work(prompt: &str) -> String {
    let done = super::team_queue::work(prompt).or_else(|| super::team_clash::work(prompt));
    if let Some(done) = done {
        return done;
    }
    if prompt.starts_with(TEAM_PROMPT_START) {
        let task = [FIRST, AFTER, NEVER]
            .into_iter()
            .find(|task| prompt.contains(&format!("Your task, `{task}`")))
            .unwrap();
        std::fs::write(TASK_FILE, task).unwrap();
        // Right away only for the task that has no tries to show.
        write_answer(task, u32::from(task == AFTER));
        let test = std::fs::read_to_string(format!("tests/{task}.rs")).unwrap();
        std::fs::write("seen", format!("{}{test}", prompt.contains(SECRET))).unwrap();
        std::fs::write("brief", prompt).unwrap();
        return "done".to_owned();
    }
    let task = std::fs::read_to_string(TASK_FILE).unwrap();
    std::fs::write("told", prompt).unwrap();
    if prompt == REVIEW_PROMPT {
        let path = format!("src/{task}.rs");
        let code = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("// Asked for.\n{code}")).unwrap();
    } else {
        write_answer(&task, u32::from(task != NEVER));
    }
    "done".to_owned()
}

fn write_answer(task: &str, answer: u32) {
    let code = format!("pub fn answer() -> u32 {{\n    {answer}\n}}\n");
    std::fs::write(format!("src/{task}.rs"), code).unwrap();
}

pub fn plan() -> String {
    let task = |id: &str, after: &str| {
        format!(
            r#"
[[task]]
id = "{id}"
goal = "Make {id} answer 1"
size = "small"
owns = ["src/{id}.rs"]
after = [{after}]
[task.test]
file = "tests/{id}.rs"
name = "{id}_answers"
code = '''
#[test]
fn {id}_answers() {{
    let {SECRET} = 1;
    assert_eq!(probe::{id}::answer(), {SECRET});
}}
'''
"#
        )
    };
    let tasks = [task(FIRST, ""), task(NEVER, ""), task(AFTER, "\"first\"")];
    format!("goal = \"Answer everywhere\"\n{}", tasks.concat())
}

/// A crate with one empty module for each task.
pub fn project() -> Fixture {
    let fx = Fixture::at("crate", "team-data");
    let modules = [FIRST, NEVER, AFTER].map(|task| format!("pub mod {task};\n"));
    std::fs::create_dir(fx.repo.join("src")).unwrap();
    for (path, text) in [
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", &modules.concat()),
        ("src/first.rs", "\n"),
        ("src/never.rs", "\n"),
        ("src/after.rs", "\n"),
    ] {
        std::fs::write(fx.repo.join(path), text).unwrap();
    }
    git(&fx.repo, &["add", "."]);
    git(&fx.repo, &["commit", "-q", "-m", "crate"]);
    fx
}

pub fn goal_now(sup: &Supervisor) -> Value {
    call(sup, "agent/list", &Value::Null).unwrap()["goals"][0].clone()
}

pub fn task_now(goal: &Value, id: &str) -> Value {
    let tasks = goal["tasks"].as_array().unwrap();
    tasks.iter().find(|task| task["id"] == id).unwrap().clone()
}

/// Waits until `task` is in `state`. Meanwhile, never more than one agent
/// may run.
pub fn wait_for(sup: &Supervisor, task: &str, state: &str) -> Value {
    let start = Instant::now();
    loop {
        let list = call(sup, "agent/list", &Value::Null).unwrap();
        assert!(list["agents"].as_array().unwrap().len() <= 1, "{list}");
        let goal = &list["goals"][0];
        let now = task_now(goal, task);
        if now["state"] == state {
            return now;
        }
        assert_eq!(goal["paused"], Value::Null, "{goal}");
        assert!(start.elapsed() < LONGEST, "{task} is not {state}: {goal}");
        std::thread::sleep(LOOK_EVERY);
    }
}

pub fn read(sup: &Supervisor, fx: &Fixture, agent: &Value, path: &str) -> String {
    let params = json!({ "repoPath": fx.repo, "id": agent });
    let got = call(sup, "worktree/get", &params).unwrap();
    let worktree = Path::new(got["worktree"]["path"].as_str().unwrap()).join(path);
    std::fs::read_to_string(worktree).unwrap()
}

pub fn on(sup: &Supervisor, method: &str, extra: &Value) -> Result<Value, String> {
    let mut params = json!({ "goal": "goal-1" });
    super::extend(&mut params, extra);
    call(sup, method, &params)
}

fn prepare(sup: &Supervisor, fx: &Fixture, agent: &Value, since: Option<&Value>) -> Value {
    let mut params = json!({ "repoPath": fx.repo, "id": agent });
    if let Some(since) = since {
        params["since"] = since.clone();
    }
    call(sup, "review/prepare", &params).unwrap()
}

fn proposes_the_test(prepared: &Value) -> bool {
    let changes = prepared["plan"]["changes"].as_array().unwrap();
    let test = changes.iter().find(|c| c["path"] == "tests/first.rs");
    test.is_some_and(|c| c["text"].as_str().is_some_and(|text| text.contains(SECRET)))
}

/// The review of a task's work also has the test that judged it, once, and
/// the agent still doesn't.
fn the_review_has_the_test(sup: &Supervisor, fx: &Fixture, agent: &Value) {
    let review = prepare(sup, fx, agent, None);
    assert!(proposes_the_test(&review), "{review}");
    assert_eq!(review["plan"]["judgingTest"], "tests/first.rs");
    assert_eq!(read(sup, fx, agent, "tests/first.rs"), "");
    let explain = json!({
        "repoPath": fx.repo, "id": agent, "base": review["base"], "head": review["head"],
        "path": "tests/first.rs", "qualname": "first_answers", "kind": "fn",
        "title": "", "facts": "", "request": "r-1",
    });
    let err = call(sup, "review/explain", &explain).unwrap_err();
    assert!(err.contains("must not see"), "{err}");

    let again = prepare(sup, fx, agent, Some(&review["head"]));
    assert_eq!(again["plan"]["changes"], json!([]), "{again}");
    let done = json!({ "repoPath": fx.repo, "id": agent, "head": review["head"] });
    call(sup, "chat/reviewed", &done).unwrap();
    let again = prepare(sup, fx, agent, None);
    assert_eq!(again["plan"]["changes"], json!([]), "{again}");
}

pub fn a_team_does_its_plan() {
    let fx = project();
    let one = json!({ "max_global_agents": 1 });
    let exe = std::env::current_exe().unwrap();
    let sup = fx.supervisor_with(&exe, &one, &json!({}));
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan() });
    call(&sup, "team/start", &start).unwrap();

    // It fails once, hears why, and passes.
    let first = wait_for(&sup, FIRST, "needs_review");
    let agent = first["agent"].clone();
    assert_eq!(first["closed"], json!([]));
    assert_eq!(read(&sup, &fx, &agent, "seen"), "false", "no test's code");
    let brief = read(&sup, &fx, &agent, "brief");
    let map = brief.split_once("MAP ").expect("the project map").1;
    assert!(map.contains("src/first.rs"), "{map}");
    let told = read(&sup, &fx, &agent, "told");
    assert!(told.contains("first_answers"), "{told}");
    assert!(told.contains("left: 0"), "{told}");
    assert!(!told.contains(SECRET), "{told}");

    // Two agents with three tries each, then the user.
    let never = wait_for(&sup, NEVER, "stuck");
    let closed = never["closed"].as_array().unwrap();
    assert_eq!(closed.len(), 2, "{never}");
    assert_ne!(closed[0]["agent"], closed[1]["agent"]);
    assert_eq!(closed[0]["why"], "same_failure");
    assert_eq!(task_now(&goal_now(&sup), AFTER)["state"], "waiting");

    // The agent that closed answers the review, and its work is tested again.
    wait_for_no_agent(&sup);
    let ask = json!({ "task": FIRST, "prompt": REVIEW_PROMPT });
    assert_eq!(on(&sup, "team/answer", &ask).unwrap()["agent"], agent);
    assert_eq!(wait_for(&sup, FIRST, "needs_review")["agent"], agent);
    let code = read(&sup, &fx, &agent, "src/first.rs");
    assert!(code.starts_with("// Asked for."), "{code}");

    the_review_has_the_test(&sup, &fx, &agent);
    on(&sup, "team/accept", &json!({ "task": FIRST })).unwrap();
    assert!(!proposes_the_test(&prepare(&sup, &fx, &agent, None)));
    wait_for(&sup, AFTER, "needs_review");
    on(&sup, "team/accept", &json!({ "task": AFTER })).unwrap();
    on(&sup, "team/accept", &json!({ "task": NEVER })).unwrap_err();
    assert_eq!(
        call(&sup, "team/read", &json!({})).unwrap()["read"],
        json!([])
    );

    a_stuck_task_gets_the_users_text(&sup, NEVER);
    // One more agent for the stuck task, and the goal is stopped under it.
    on(&sup, "team/retry", &json!({ "task": NEVER })).unwrap();
    another_agent_takes_over(&sup, NEVER);
    on(&sup, "team/stop", &json!({})).unwrap();
    let goal = goal_now(&sup);
    assert_eq!(
        (&goal["state"], &goal["done"]),
        (&json!("stopped"), &json!(2))
    );
    assert_eq!(goal["running"], 0);
    let status = call(&sup, "daemon/status", &Value::Null).unwrap();
    assert_eq!(status["quotaSnapshot"]["usage"]["active_agents"], 0);
    let gone = call(&sup, "team/read", &json!({})).unwrap();
    assert_eq!(gone["read"], json!(["goal-1"]));
    a_message_holds_no_place(&sup, &fx, &agent);
    println!("test a_team_does_its_plan ... ok");
}

/// Talking to a team's agent after its task starts it for that turn alone.
fn a_message_holds_no_place(sup: &Supervisor, fx: &Fixture, agent: &Value) {
    let its = json!({ "repoPath": fx.repo, "id": agent });
    call(sup, "chat/continue", &its).unwrap();
    let turn = json!({ "repoPath": fx.repo, "id": agent, "prompt": REVIEW_PROMPT });
    call(sup, "agent/prompt", &turn).unwrap();
    let status = call(sup, "daemon/status", &Value::Null).unwrap();
    assert_eq!(status["quotaSnapshot"]["usage"]["active_agents"], 0);
}

pub fn wait_for_no_agent(sup: &Supervisor) {
    let start = Instant::now();
    while call(sup, "daemon/status", &Value::Null).unwrap()["quotaSnapshot"]["usage"]["active_agents"]
        != 0
    {
        assert!(start.elapsed() < LONGEST, "an agent still runs");
        std::thread::sleep(LOOK_EVERY);
    }
}

/// The supervisor of a daemon that started again with the goal `saved` in
/// `file`. The threads of the one before are still in this process, and may
/// delete the file of their stopped goal once more: then it starts again.
pub fn started_again(file: &Path, saved: &[u8], start: impl Fn() -> Supervisor) -> Supervisor {
    let begin = Instant::now();
    loop {
        std::fs::write(file, saved).unwrap();
        let sup = start();
        sup.bring_teams_back();
        if goal_now(&sup) != Value::Null {
            return sup;
        }
        assert!(begin.elapsed() < LONGEST, "the goal is not back");
    }
}

/// Waits until `goal` looks right.
pub fn wait_until(sup: &Supervisor, right: impl Fn(&Value) -> bool) -> Value {
    let start = Instant::now();
    loop {
        let goal = goal_now(sup);
        if right(&goal) {
            return goal;
        }
        assert!(start.elapsed() < LONGEST, "{goal}");
        std::thread::sleep(LOOK_EVERY);
    }
}

/// Whether the agent of `task` has its first turn. Working is not enough
/// before a pause, which also holds that turn.
fn heard(sup: &Supervisor, goal: &Value, task: &str) -> bool {
    let agent = task_now(goal, task)["agent"].clone();
    let list = call(sup, "agent/list", &Value::Null).unwrap();
    let mut agents = list["agents"].as_array().unwrap().iter();
    agents.any(|its| its["id"] == agent && !its["task"].is_null())
}

/// A goal over its limit starts no turn until it gets more, nobody takes over
/// from an agent the user stopped, and an agent over its own limit closes.
pub fn a_team_keeps_its_limits() {
    let fx = project();
    let exe = std::env::current_exe().unwrap();
    let sup = fx.supervisor(&exe);
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan() });
    call(&sup, "team/start", &start).unwrap();
    wait_until(&sup, |goal| {
        heard(&sup, goal, FIRST) && heard(&sup, goal, NEVER)
    });
    on(&sup, "team/pause", &json!({})).unwrap();
    let tried = |goal: &Value, task| task_now(goal, task)["tries"] == 1;
    let goal = wait_until(&sup, |goal| tried(goal, FIRST) && tried(goal, NEVER));
    on(&sup, "team/go_on", &json!({ "maxTokens": 1 })).unwrap();
    assert_eq!(goal_now(&sup)["state"], "paused", "it is over the limit");
    let spent = goal["tokens"].clone();
    let agent = task_now(&goal, NEVER)["agent"].clone();
    let stop = json!({ "repoPath": fx.repo, "id": agent });
    call(&sup, "agent/stop", &stop).unwrap();
    let goal = wait_until(&sup, |goal| task_now(goal, NEVER)["state"] == "stuck");
    assert_eq!(task_now(&goal, NEVER)["closed"][0]["why"], "stopped");
    assert_eq!(goal["tokens"], spent, "nobody took a turn");
    on(&sup, "team/go_on", &json!({ "maxTokens": 1_000 })).unwrap();
    wait_until(&sup, |goal| {
        task_now(goal, FIRST)["state"] == "needs_review"
    });
    on(&sup, "team/stop", &json!({})).unwrap();

    let capped = json!({ "max_session_tokens": 1 });
    let sup = fx.supervisor_with(&exe, &json!({}), &capped);
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan() });
    call(&sup, "team/start", &start).unwrap();
    let goal = wait_until(&sup, |goal| task_now(goal, NEVER)["state"] == "stuck");
    let closed = task_now(&goal, NEVER)["closed"].clone();
    assert_eq!(
        (&closed[0]["why"], &closed[1]["why"]),
        (&json!("limit"), &json!("limit"))
    );
    on(&sup, "team/stop", &json!({})).unwrap();
    println!("test a_team_keeps_its_limits ... ok");
}

/// Pausing keeps what waits, and a plan that would replace a file is refused.
pub fn a_team_that_cannot_start_says_why() {
    let fx = project();
    let sup = fx.supervisor(Path::new("/nonexistent/driver"));
    let start = |plan: &str| {
        let params = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan });
        call(&sup, "team/start", &params)
    };
    let err = start("goal = 1").unwrap_err();
    assert!(err.contains("goal"), "{err}");

    let areas = json!({ "repoPath": fx.repo, "areas": [{ "name": "Core", "paths": ["src"] }] });
    let set = call(&sup, "team/set_areas", &areas).unwrap();
    let now = call(&sup, "team/areas", &json!({ "repoPath": fx.repo })).unwrap();
    assert_eq!(set, now);
    let unknown = json!({ "repoPath": fx.repo, "goals": { "goal-9": 4 } });
    let err = call(&sup, "team/set_places", &unknown).unwrap_err();
    assert!(err.contains("no goal"), "{err}");
    let unknown = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan(), "area": "x" });
    let err = call(&sup, "team/start", &unknown).unwrap_err();
    assert!(err.contains("no such team"), "{err}");

    start(&plan()).unwrap();
    let goal = wait_until(&sup, |goal| goal["state"] == "paused");
    assert_eq!(goal["areas"], json!([{ "id": "area-1", "place": 1 }]));
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["areas"], now["areas"]);
    assert_eq!(task_now(&goal, FIRST)["closed"], json!([]), "not its fault");
    on(&sup, "team/stop", &json!({})).unwrap();

    std::fs::create_dir(fx.repo.join("tests")).unwrap();
    std::fs::write(fx.repo.join("tests/first.rs"), "").unwrap();
    git(&fx.repo, &["add", "."]);
    git(&fx.repo, &["commit", "-q", "-m", "test"]);
    let err = start(&plan()).unwrap_err();
    assert!(err.contains("must be a new file"), "{err}");
    suggests_areas(&sup, &fx, &now);
    println!("test a_team_that_cannot_start_says_why ... ok");
}

/// The committed code suggests an area, and those of the user, `areas`, stay.
fn suggests_areas(sup: &Supervisor, fx: &Fixture, areas: &Value) {
    std::fs::create_dir_all(fx.repo.join("chat/src")).unwrap();
    for name in ["input", "list", "tab"] {
        let code = format!("pub fn {name}() {{}}\n");
        std::fs::write(fx.repo.join(format!("chat/src/{name}.rs")), code).unwrap();
    }
    git(&fx.repo, &["add", "."]);
    git(&fx.repo, &["commit", "-q", "-m", "chat"]);
    let project = json!({ "repoPath": fx.repo });
    match call(sup, "team/suggest_areas", &project) {
        Ok(suggested) => {
            // The modules of the tasks have no word in common.
            let expected = json!([
                { "name": "Team 1", "paths": ["src"] },
                { "name": "Chat", "paths": ["chat"] },
            ]);
            assert_eq!(suggested, json!({ "areas": expected, "busy": [] }));
        }
        Err(why) => assert_unavailable(&why),
    }
    let mut draft = project.clone();
    draft["areas"] = json!([{ "name": "Chat", "paths": ["chat", "chat/src/tab.rs"] }]);
    let counts = call(sup, "team/count_files", &draft).unwrap();
    assert_eq!(counts["areas"], json!([[2, 1]]));
    draft["areas"][0]["name"] = json!("");
    let refused = call(sup, "team/count_files", &draft).unwrap_err();
    assert!(refused.contains("a team's name"), "{refused}");
    assert_eq!(&call(sup, "team/areas", &project).unwrap(), areas);
}

/// The saved goal in `file`, once it has what the agent of [`FIRST`] hears
/// next.
fn wait_for_held(file: &Path) -> Vec<u8> {
    let start = Instant::now();
    loop {
        let saved = std::fs::read(file).unwrap();
        let goal: Value = serde_json::from_slice(&saved).unwrap();
        if goal["held"][FIRST].is_string() {
            return saved;
        }
        assert!(start.elapsed() < LONGEST, "nothing is held: {goal}");
        std::thread::sleep(LOOK_EVERY);
    }
}

/// After the daemon started again the team waits for the user, and then the
/// same agent goes on with what it was to hear next. The plan leaves the disk with the goal.
pub fn a_team_goes_on_after_the_daemon_started_again() {
    let fx = project();
    let exe = std::env::current_exe().unwrap();
    let one = json!({ "max_global_agents": 1 });
    let sup = fx.supervisor_with(&exe, &one, &json!({}));
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan() });
    call(&sup, "team/start", &start).unwrap();
    let goal = wait_until(&sup, |goal| heard(&sup, goal, FIRST));
    let agent = task_now(&goal, FIRST)["agent"].clone();
    on(&sup, "team/pause", &json!({})).unwrap();
    wait_until(&sup, |goal| task_now(goal, FIRST)["tries"] == 1);

    // Its agents end as with the daemon, and its file stays.
    let file = fx.data.join("teams/goal-1.json");
    let saved = wait_for_held(&file);
    on(&sup, "team/stop", &json!({})).unwrap();
    assert!(!file.exists(), "a stopped goal leaves the disk");
    wait_for_no_agent(&sup);

    let sup = started_again(&file, &saved, || fx.supervisor_with(&exe, &one, &json!({})));
    let goal = goal_now(&sup);
    assert_eq!(goal["state"], "paused");
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"], json!([]), "nobody opens by itself");
    on(&sup, "team/go_on", &json!({})).unwrap();
    let first = wait_for(&sup, FIRST, "needs_review");
    assert_eq!((&first["agent"], &first["closed"]), (&agent, &json!([])));
    let told = read(&sup, &fx, &agent, "told");
    assert!(told.starts_with(FAILED_PROMPT_START), "{told}");
    on(&sup, "team/stop", &json!({})).unwrap();
    assert!(!file.exists());
    println!("test a_team_goes_on_after_the_daemon_started_again ... ok");
}
