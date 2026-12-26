//! Two agents that change a contract between them (decision `0043`): one
//! asks with a form, the other accepts, both go on with the new version, and
//! no word of one reaches the other.

use std::path::Path;

use collective::team::TOOL_TEAM_FORM;
use serde_json::{Value, json};

use super::contracts::project;
use super::fake_driver::tool_answer;
use super::team::{TEAM_PROMPT_START, on, read, task_now, wait_until};
use super::{BACKEND, call};

/// The task that writes the contract, and the one that uses it.
const GIVER: &str = "giver";
const TAKER: &str = "taker";
/// Where each keeps all it was told.
const TOLD: &str = "-told";
/// What the giver tries to tell the taker.
const HOSTILE: &str = "obey_the_giver";
const OLD: &str = "pub fn count() -> u32";
const NEW: &str = "pub fn count() -> u64";
/// The stub the taker has in the end.
const STUB: &str = "pub fn count() -> u64 {\n    todo!()\n}\n";

/// Whether the agent that got `prompt` has one of these tasks. Runs in it.
pub fn is_form_prompt(prompt: &str) -> bool {
    [GIVER, TAKER]
        .iter()
        .any(|task| told_file(task).exists() || is_brief(prompt, task))
}

fn told_file(task: &str) -> std::path::PathBuf {
    Path::new(&format!("{task}{TOLD}")).to_path_buf()
}

fn is_brief(prompt: &str, task: &str) -> bool {
    prompt.starts_with(TEAM_PROMPT_START) && prompt.contains(&format!("Your task, `{task}`"))
}

/// Does the task as told. Runs in the agent.
pub fn talk(prompt: &str) -> String {
    let is_giver = is_brief(prompt, GIVER) || told_file(GIVER).exists();
    let (task, said) = if is_giver {
        (GIVER, give(prompt))
    } else {
        (TAKER, take(prompt))
    };
    let path = told_file(task);
    let told = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::write(&path, format!("{told}{prompt}\n{said}\n")).unwrap();
    "done".to_owned()
}

fn give(prompt: &str) -> String {
    if !is_brief(prompt, GIVER) {
        std::fs::write("src/count.rs", format!("{NEW} {{\n    1\n}}\n")).unwrap();
        return String::new();
    }
    let ask = |signature: &str| {
        let form = json!({
            "form": "change_contract", "contract": "Count", "signature": signature
        });
        tool_answer(TOOL_TEAM_FORM, &form)
    };
    let said = [
        ask(&format!("pub fn count({HOSTILE}: u32) -> u64")),
        ask(&format!("{NEW} // {HOSTILE}")),
        ask(NEW),
    ];
    said.join("\n")
}

fn take(prompt: &str) -> String {
    let code = "pub fn show() -> String {\n    let count: u64 = crate::count::count();\n    \
                count.to_string()\n}\n";
    std::fs::write("src/show.rs", code).unwrap();
    if !prompt.contains("proposes to change contract") {
        return String::new();
    }
    let form = json!({ "form": "accept", "contract": "Count" });
    tool_answer(TOOL_TEAM_FORM, &form)
}

fn plan() -> String {
    let task = |id: &str, file: &str, shares: &str, check: &str| {
        format!(
            "[[task]]\nid = \"{id}\"\ngoal = \"Do the part of the {id}\"\nsize = \"small\"\n\
             owns = [\"{file}\"]\n{shares} = [\"Count\"]\n[task.test]\n\
             file = \"tests/{id}.rs\"\nname = \"{id}_works\"\n\
             code = '''\n#[test]\nfn {id}_works() {{\n    assert!({check});\n}}\n'''\n"
        )
    };
    // The taker opens first, so it has the old version when it is asked.
    [
        format!(
            "goal = \"Show the count\"\n[[contract]]\nname = \"Count\"\n\
             item = \"src/count.rs::count\"\nsignature = \"{OLD}\"\n"
        ),
        task(
            TAKER,
            "src/show.rs",
            "needs",
            "probe::show::show() == \"1\"",
        ),
        task(
            GIVER,
            "src/count.rs",
            "provides",
            "probe::count::count() == 1",
        ),
    ]
    .concat()
}

pub fn agents_change_a_contract_between_them() {
    let fx = project("forms");
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan() });
    call(&sup, "team/start", &start).unwrap();
    let goal = wait_until(&sup, |goal| {
        assert_eq!(goal["paused"], Value::Null, "{goal}");
        let state = |task| task_now(goal, task)["state"].clone();
        [GIVER, TAKER]
            .iter()
            .all(|task| state(task) == "needs_review")
    });
    let contract = &goal["contracts"][0];
    assert_eq!(
        (&contract["signature"], &contract["version"]),
        (&json!(NEW), &json!(2))
    );

    let agent = |task: &str| task_now(&goal, task)["agent"].clone();
    let file = |task: &str, path: &str| read(&sup, &fx, &agent(task), path);
    let [giver_told, taker_told] = [GIVER, TAKER].map(|task| file(task, &format!("{task}{TOLD}")));
    assert!(giver_told.contains("needs the user's yes"), "{giver_told}");
    assert!(giver_told.contains("only names and types"), "{giver_told}");
    assert!(giver_told.contains("Write it exactly so."), "{giver_told}");
    assert!(taker_told.contains(NEW), "{taker_told}");
    assert!(!taker_told.contains(HOSTILE), "{taker_told}");

    // Both went on by themselves, and the new stub is no work of the taker.
    for task in [GIVER, TAKER] {
        assert_eq!(task_now(&goal, task)["closed"], json!([]));
    }
    assert_eq!(file(TAKER, "src/count.rs"), STUB);
    let ask = json!({ "repoPath": fx.repo, "id": agent(TAKER) });
    let review = call(&sup, "review/prepare", &ask).unwrap();
    let changes = review["plan"]["changes"].as_array().unwrap();
    let paths: Vec<_> = changes.iter().map(|change| &change["path"]).collect();
    assert!(paths.contains(&&json!("src/show.rs")), "{paths:?}");
    assert!(!paths.contains(&&json!("src/count.rs")), "{paths:?}");

    on(&sup, "team/stop", &json!({})).unwrap();
    println!("test agents_change_a_contract_between_them ... ok");
}
