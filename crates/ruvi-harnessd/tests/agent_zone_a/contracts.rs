//! Two agents that share a contract (decision `0036`): both start at once on
//! a stub, a contract that fails fails for both, and neither ever gets a
//! comment, the test's code or the output of the other.

use std::path::Path;

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::team::{
    LOOK_EVERY, MANIFEST, TEAM_PROMPT_START, goal_now, on, read, task_now, wait_until,
};
use super::{BACKEND, Fixture, call, git::git};

/// The task that writes the contract, and the one that uses it.
const WRITER: &str = "writer";
const READER: &str = "reader";
/// Added to a task's name: what its agent saw, and all it was told.
const SEEN: &str = "-seen";
const TOLD: &str = "-told";
/// How the harness starts to tell each side that the two fail together.
const WRITER_FAILED: &str = "Your own test passes.";
const READER_FAILED: &str = "The test `reader_shows` passes with your work alone.";
/// How the harness tells the writer that it changed what was agreed.
const NOT_KEPT: &str = "does not keep what was agreed";
/// The code of the stub, where the contract is a new file.
const STUB: &str = "pub fn count() -> u32 {\n    todo!()\n}\n";
/// Words that each side has and the other may never get.
const OF_THE_WRITER: &str = "word_of_the_writer";
const OF_THE_READER: &str = "word_of_the_reader";
const OF_THE_TEST: &str = "word_of_the_test";
/// The reader's part and check in the first plan, which nothing passes, and
/// what the user puts in their place.
const WRONG_PART: &str = "Do a part that never ends";
const WRONG_CHECK: &str = "starts_with('9')";
const READER_PART: &str = "Do the part of the reader";
const READER_CHECK: &str = "starts_with('3')";

/// Whether the agent that got `prompt` has one of these tasks. Runs in it.
pub fn is_shared_prompt(prompt: &str) -> bool {
    let told = |task: &str| Path::new(&format!("{task}{TOLD}")).exists();
    [WRITER, READER]
        .iter()
        .any(|task| told(task) || is_brief(prompt, task))
}

fn is_brief(prompt: &str, task: &str) -> bool {
    prompt.starts_with(TEAM_PROMPT_START) && prompt.contains(&format!("Your task, `{task}`"))
}

/// Does the task as told. Runs in the agent.
pub fn work_on_shared(prompt: &str) -> String {
    let is_writer = is_brief(prompt, WRITER) || Path::new("writer-told").exists();
    let task = if is_writer { WRITER } else { READER };
    while prompt.contains(WRONG_PART) {
        // Until the user stops it.
        std::thread::sleep(LOOK_EVERY);
    }
    if is_brief(prompt, task) {
        let code = std::fs::read_to_string("src/count.rs").unwrap();
        std::fs::write(format!("{task}{SEEN}"), code).unwrap();
    }
    let path = format!("{task}{TOLD}");
    let told = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::write(&path, format!("{told}{prompt}\n")).unwrap();
    if is_writer {
        // Another type first, then a wrong number, then what the reader needs.
        let (kind, count) = match prompt {
            _ if prompt.starts_with(WRITER_FAILED) => ("u32", 3),
            _ if prompt.contains(NOT_KEPT) => ("u32", 1),
            _ => ("u64", 1),
        };
        let code = format!(
            "// {OF_THE_WRITER}\npub fn count() -> {kind} {{\n    println!(\"{OF_THE_WRITER}\");\n    {count}\n}}\n"
        );
        std::fs::write("src/count.rs", code).unwrap();
    } else {
        let code = format!(
            "// {OF_THE_READER}\npub fn show() -> String {{\n    println!(\"{OF_THE_READER}\");\n    format!(\"{{}} {OF_THE_READER}\", crate::count::count())\n}}\n"
        );
        std::fs::write("src/show.rs", code).unwrap();
    }
    "done".to_owned()
}

fn plan() -> String {
    let task = |id: &str, file: &str, shares: &str, test: &str, check: &str| {
        format!(
            r#"
[[task]]
id = "{id}"
goal = "Do the part of the {id}"
size = "small"
owns = ["{file}"]
{shares} = ["Count"]
[task.test]
file = "tests/{id}.rs"
name = "{test}"
code = '''
#[test]
fn {test}() {{
    let {OF_THE_TEST} = {check};
    assert!({OF_THE_TEST}, "{OF_THE_TEST}");
}}
'''
"#
        )
    };
    let counts = "probe::count::count() > 0";
    let shows = &format!("probe::show::show().{READER_CHECK}");
    [
        "goal = \"Show the count\"\n[[contract]]\nname = \"Count\"\nitem = \"src/count.rs::count\"\n\
         signature = \"pub fn count() -> u32\"\n"
            .to_owned(),
        task(READER, "src/show.rs", "needs", "reader_shows", shows),
        task(WRITER, "src/count.rs", "provides", "writer_counts", counts),
    ]
    .concat()
}

/// A crate called `name` where the file of the contract does not exist yet.
pub fn project(name: &str) -> Fixture {
    let fx = Fixture::at(name, &format!("{name}-data"));
    std::fs::create_dir(fx.repo.join("src")).unwrap();
    for (path, text) in [
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod show;\n"),
        ("src/show.rs", "\n"),
    ] {
        std::fs::write(fx.repo.join(path), text).unwrap();
    }
    git(&fx.repo, &["add", "."]);
    git(&fx.repo, &["commit", "-q", "-m", "crate"]);
    fx
}

/// Its next agent, and the test on both works, go by the new text.
fn the_user_mends_the_reader(sup: &Supervisor, fx: &Fixture) {
    let agent = task_now(&goal_now(sup), READER)["agent"].clone();
    let stop = json!({ "repoPath": fx.repo, "id": agent });
    call(sup, "agent/stop", &stop).unwrap();
    wait_until(sup, |goal| task_now(goal, READER)["state"] == "stuck");
    let old = on(sup, "team/plan", &json!({})).unwrap();
    let text = old["text"].as_str().unwrap();
    let text = text
        .replace(WRONG_PART, READER_PART)
        .replace(WRONG_CHECK, READER_CHECK);
    let new = json!({ "task": READER, "hash": old["hash"], "text": text });
    let changed = on(sup, "team/change_task", &new).unwrap();
    assert_eq!(changed["problems"], json!([]));
    on(sup, "team/retry", &json!({ "task": READER })).unwrap();
}

pub fn a_broken_contract_fails_both_sides() {
    let fx = project("shared");
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let start = |plan: &str| json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan });
    let bad = plan().replace("-> u32\"", "-> impl Copy\"");
    let refused = call(&sup, "team/start", &start(&bad)).unwrap_err();
    assert!(refused.contains("Count"), "{refused}");
    let wrong = plan()
        .replace(READER_PART, WRONG_PART)
        .replace(READER_CHECK, WRONG_CHECK);
    call(&sup, "team/start", &start(&wrong)).unwrap();

    let state = |goal: &Value, task| task_now(goal, task)["state"].clone();
    // Neither waits for the other to start.
    wait_until(&sup, |goal| {
        assert_eq!(goal["paused"], Value::Null, "{goal}");
        [WRITER, READER]
            .iter()
            .all(|task| state(goal, task) == "working")
    });
    the_user_mends_the_reader(&sup, &fx);
    let goal = wait_until(&sup, |goal| {
        assert_eq!(goal["paused"], Value::Null, "{goal}");
        [WRITER, READER]
            .iter()
            .all(|task| state(goal, task) == "needs_review")
    });
    let contract = &goal["contracts"][0];
    assert_eq!(
        (&contract["owner"], &contract["users"], &contract["version"]),
        (&json!(WRITER), &json!([READER]), &json!(1))
    );

    let agent = |task: &str| task_now(&goal, task)["agent"].clone();
    let file = |task: &str, path: &str| read(&sup, &fx, &agent(task), path);
    let [writer_told, reader_told] =
        [WRITER, READER].map(|task| file(task, &format!("{task}{TOLD}")));
    assert!(writer_told.contains(NOT_KEPT), "{writer_told}");
    assert!(writer_told.contains(WRITER_FAILED), "{writer_told}");
    assert!(reader_told.contains(READER_FAILED), "{reader_told}");

    // The same agents went on, each with only the stub of the other.
    for (task, stopped) in [(WRITER, 0), (READER, 1)] {
        let closed = task_now(&goal, task)["closed"].clone();
        assert_eq!(closed.as_array().unwrap().len(), stopped, "{closed}");
        assert_eq!(file(task, &format!("{task}{SEEN}")), STUB);
    }
    assert_eq!(file(READER, "src/count.rs"), STUB);
    assert_eq!(file(WRITER, "src/show.rs"), "\n");
    for (told, others) in [
        (&writer_told, [OF_THE_READER, OF_THE_TEST]),
        (&reader_told, [OF_THE_WRITER, OF_THE_TEST]),
    ] {
        for word in others {
            assert!(!told.contains(word), "{word}: {told}");
        }
    }

    // The stub is no work of the reader.
    let ask = json!({ "repoPath": fx.repo, "id": agent(READER) });
    let review = call(&sup, "review/prepare", &ask).unwrap();
    let changes = review["plan"]["changes"].as_array().unwrap();
    let paths: Vec<_> = changes.iter().map(|change| &change["path"]).collect();
    assert!(paths.contains(&&json!("src/show.rs")), "{paths:?}");
    assert!(!paths.contains(&&json!("src/count.rs")), "{paths:?}");

    let tests = fx.data.join("team-tests");
    assert!(tests.exists());
    on(&sup, "team/stop", &json!({})).unwrap();
    println!("test a_broken_contract_fails_both_sides ... ok");
}
