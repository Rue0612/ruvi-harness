//! `code/organize` end to end, on the fake driver: an agent that only reads
//! puts the parts of the program in folders, a wrong answer is asked again
//! once, and nothing of the agent stays.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ruvi_harnessd::agent_memory_search::TOOL_MEMORY_SEARCH;
use ruvi_harnessd::agent_team::TOOL_PROPOSE_TEAM;
use ruvi_harnessd::code_organize::QUESTION_START;
use serde_json::{Value, json};

use super::fake_driver::tool_answer;
use super::{Fixture, STALL_LIMIT, call, git};

/// How the daemon asks after a wrong answer.
const AGAIN_START: &str = "That can't be used";
/// The project chat's tool that opens another agent.
const TOOL_OPEN_AGENT: &str = "open_agent";
/// What a tool that isn't there answers.
const NO_SUCH_TOOL: &str = "unknown tool";
/// Whether the agent, which is a process of its own, was told to be.
static IS_NEVER_RIGHT: AtomicBool = AtomicBool::new(false);
/// Words of the user that make the fake driver answer like this.
const NEVER_RIGHT: &str = "never right";
const RIGHT_AT_LAST: &str = "right at last";
const NO_ANSWER: &str = "no answer";
const FOLDERS: &str = "saved: disk, chats\n-: ui";

/// Whether the fake driver leaves this prompt without an answer.
pub fn never_ends(msg: &Value) -> bool {
    let prompt = msg["params"]["prompt"].as_str();
    prompt.is_some_and(|text| text.starts_with(QUESTION_START) && text.contains(NO_ANSWER))
}

/// What the fake driver answers. Runs in the agent.
pub fn answer(prompt: &str) -> Option<String> {
    if prompt.starts_with(AGAIN_START) {
        let is_wrong = IS_NEVER_RIGHT.load(Ordering::Relaxed);
        return Some(if is_wrong { "saved: disk" } else { FOLDERS }.to_owned());
    }
    if !prompt.starts_with(QUESTION_START) {
        return None;
    }
    let can_write = std::fs::write("new.txt", "x").is_ok();
    if can_write || !Path::new("src/disk.rs").exists() {
        return Some("it must read the files and change none".to_owned());
    }
    for tool in [TOOL_MEMORY_SEARCH, TOOL_OPEN_AGENT, TOOL_PROPOSE_TEAM] {
        let answer = tool_answer(tool, &json!({ "query": "disk" }));
        assert!(answer.contains(NO_SUCH_TOOL), "it has {tool}: {answer}");
    }
    IS_NEVER_RIGHT.store(prompt.contains(NEVER_RIGHT), Ordering::Relaxed);
    let wrong = prompt.contains(NEVER_RIGHT) || prompt.contains(RIGHT_AT_LAST);
    Some(if wrong { "saved: disk, web" } else { FOLDERS }.to_owned())
}

fn program(fx: &Fixture) {
    std::fs::create_dir(fx.repo.join("src")).unwrap();
    for (file, text) in [
        ("lib.rs", "pub mod chats;\npub mod disk;\npub mod ui;\n"),
        ("disk.rs", "//! Keeps texts.\npub fn save() {}\n"),
        ("chats.rs", "pub fn keep() {\n    crate::disk::save();\n}\n"),
        ("ui.rs", "pub fn draw() {}\n"),
    ] {
        std::fs::write(fx.repo.join("src").join(file), text).unwrap();
    }
    git(&fx.repo, &["add", "."]);
    git(&fx.repo, &["commit", "-q", "-m", "a program"]);
}

pub fn an_agent_puts_the_parts_in_folders() {
    let fx = &Fixture::new();
    program(fx);
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let ask = |method: &str, mut params: Value| {
        params["repoPath"] = json!(fx.repo);
        call(&sup, method, &params)
    };
    let organize = |how: &str, words: &str| {
        ask(
            "code/organize",
            json!({ "dir": "", "how": how, "words": words }),
        )
    };
    let nothing_stays = || {
        assert_eq!(fx.worktree_count(&sup), 0);
        for list in ["worktrees", "chats"] {
            let projects = std::fs::read_dir(fx.data.join(list)).unwrap().flatten();
            let left = projects.flat_map(|project| std::fs::read_dir(project.path()).unwrap());
            assert_eq!(left.count(), 0, "{list}");
        }
    };
    ask("code/map", json!({})).unwrap();
    let folders = json!({ "saved": ["chats", "disk"] });
    let made = organize("jobs", "").unwrap();
    assert_eq!(made, json!({ "folders": folders, "by": super::BACKEND }));
    nothing_stays();
    assert_eq!(
        organize("words", RIGHT_AT_LAST).unwrap()["folders"],
        folders
    );

    let refused = organize("words", NEVER_RIGHT).unwrap_err();
    assert!(
        refused.contains("these parts are missing: chats, "),
        "{refused}"
    );
    nothing_stays();
    organize("words", " ").unwrap_err();
    let links = organize("links", "").unwrap();
    assert_eq!(links, json!({ "folders": {}, "by": null }), "too few parts");

    // Only what the user keeps is there the next time.
    let shown = || ask("code/map", json!({})).unwrap()["programs"][0]["folders"].take();
    assert_eq!(shown(), json!({}));
    ask(
        "code/keep_folders",
        json!({ "dir": "", "folders": folders }),
    )
    .unwrap();
    assert_eq!(shown(), folders);

    std::thread::scope(|scope| {
        let asked = scope.spawn(|| organize("words", NO_ANSWER));
        let start = Instant::now();
        // It may not have started yet.
        while !asked.is_finished() {
            assert!(start.elapsed() < STALL_LIMIT, "a stop does not end it");
            ask("code/organize_stop", json!({})).unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(asked.join().unwrap().unwrap_err().contains("stopped"));
    });
    nothing_stays();
    println!("test an_agent_puts_the_parts_in_folders ... ok");
}
