//! The project's chat: its agent starts for one answer, only reads the user's
//! files, takes no place, and goes on with its conversation or starts a new
//! one that knows the last messages.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ruvi_harnessd::agent_file_create::TOOL_CREATE_FILE;
use ruvi_harnessd::chats::CHATS_DIR;
use ruvi_harnessd::project_chat::PROJECT_CHAT;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::rules::TOLD_PROMPT;
use super::saved_chats::{NOTE, REMEMBER_PROMPT, ask, on};
use super::team::{SECRET, on as on_goal, plan, project};
use super::{BACKEND, Fixture, PRIVATE_ENV, STALL_LIMIT, WAIT_PROMPT, call, start_agent};

/// Prompt that makes the fake driver try to change what it reads.
pub const CHANGE_PROMPT: &str = "change the files";
/// Prompt that makes the fake driver answer with all it got.
pub const HEARD_PROMPT: &str = "say what you heard";
const FILE: &str = "README.md";
/// Longer than the pause after which a conversation starts again.
const PAUSE: u64 = 2 * 60 * 60;

/// What the agent could do, with `create`, its tool's answer. Runs in the
/// agent.
pub fn change(create: impl Fn(&'static str, &Value) -> String) -> String {
    let wrote = |path: &Path| std::fs::write(path, "changed").is_ok();
    let project = PathBuf::from(std::env::var_os(PRIVATE_ENV).unwrap_or_default());
    let here = [FILE, "new.txt", ".git", ".claude"].map(|path| wrote(Path::new(path)));
    json!({
        "reads": std::fs::read_to_string(FILE).unwrap_or_default(),
        "wrote": here,
        "wrote_project": wrote(&project.join(FILE)),
        "tool": create(TOOL_CREATE_FILE, &json!({ "path": "new.txt", "text": "x" })),
    })
    .to_string()
}

fn prompt(sup: &Supervisor, fx: &Fixture, prompt: &str) -> Result<String, String> {
    let params = json!({ "repoPath": fx.repo, "id": PROJECT_CHAT, "prompt": prompt,
        "mode": "build", "confirm": true });
    let turn = call(sup, "agent/prompt", &params)?;
    Ok(turn["text"].as_str().unwrap().to_owned())
}

fn say(sup: &Supervisor, fx: &Fixture, number: u64, kind: &str, text: &str) {
    let block = json!({ "writer": "tab", "block": number, "kind": kind, "text": text });
    let params = json!({ "repoPath": fx.repo, "id": PROJECT_CHAT, "blocks": [block] });
    assert_eq!(call(sup, "chat/save", &params).unwrap()["saved"], true);
}

fn open(sup: &Supervisor, fx: &Fixture, create: bool) -> Value {
    let params = json!({ "repoPath": fx.repo, "create": create });
    call(sup, "project_chat/open", &params).unwrap()
}

/// The directory of the chat.
fn dir(fx: &Fixture) -> PathBuf {
    let projects = std::fs::read_dir(fx.data.join(CHATS_DIR)).unwrap();
    let project = projects.flatten().next().unwrap().path();
    project.join(PROJECT_CHAT)
}

/// Makes the last message `PAUSE` seconds older.
fn rest(fx: &Fixture) {
    let file = dir(fx).join("chat.json");
    let mut chat: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    chat["lastUsed"] = json!(chat["lastUsed"].as_u64().unwrap() - PAUSE);
    std::fs::write(&file, chat.to_string()).unwrap();
}

/// Every file under `dir`, as text.
pub fn texts(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(texts(&path));
        } else {
            found.push(String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()).into());
        }
    }
    found
}

pub fn it_only_reads_and_takes_no_place() {
    let fx = &Fixture::new();
    let sup = fx.supervisor_with(
        &std::env::current_exe().unwrap(),
        &json!({ "max_global_agents": 1 }),
        &json!({}),
    );
    // The only place is taken.
    let other = start_agent(&sup, fx);
    // What the user saved, though no commit has it.
    for text in ["saved\n", "saved again\n"] {
        std::fs::write(fx.repo.join(FILE), text).unwrap();
        let seen: Value = serde_json::from_str(&prompt(&sup, fx, CHANGE_PROMPT).unwrap()).unwrap();
        assert_eq!(seen["reads"], text);
        assert_eq!(seen["wrote"], json!([false, false, false, false]), "{seen}");
        assert_eq!(seen["wrote_project"], false);
        let tool = seen["tool"].as_str().unwrap();
        assert!(tool.contains("unknown tool"), "{tool}");
    }
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    let ids: Vec<&Value> = list["agents"].as_array().unwrap().iter().collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(ids[0]["id"], other);
    assert_eq!(fx.worktree_count(&sup), 1, "its own files are not listed");
    on(&sup, fx, "chat/continue", PROJECT_CHAT).unwrap_err();
    on(&sup, fx, "agent/stop", &other).unwrap();
    println!("test it_only_reads_and_takes_no_place ... ok");
}

pub fn a_conversation_goes_on_until_a_pause() {
    let fx = &Fixture::new();
    std::fs::write(fx.repo.join("AGENTS.md"), "Speak softly.\n").unwrap();
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    assert_eq!(open(&sup, fx, false)["isThere"], false);
    let opened = open(&sup, fx, true);
    assert_eq!(
        (&opened["isThere"], &opened["agent"]),
        (&json!(true), &json!(BACKEND))
    );

    let first = ask(&sup, fx, PROJECT_CHAT);
    assert_eq!(
        (&first["resumed"], &first["memory"]),
        (&Value::Null, &json!(""))
    );
    say(&sup, fx, 1, "user", "the first question");
    say(&sup, fx, 2, "tool", "a file that was read");
    say(&sup, fx, 3, "agent", "the first answer");
    let second = ask(&sup, fx, PROJECT_CHAT);
    assert_eq!(
        (&second["resumed"], &second["memory"]),
        (&json!("s-1"), &json!(NOTE))
    );
    assert_eq!(second["told"], false, "it knows all of it");

    rest(fx);
    let told = prompt(&sup, fx, TOLD_PROMPT).unwrap();
    for part in [
        "Speak softly.",
        "the first question",
        "the first answer",
        "No agent is open",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    assert!(!told.contains("a file that was read"), "{told}");
    let third = ask(&sup, fx, PROJECT_CHAT);
    assert_eq!(
        (&third["resumed"], &third["memory"]),
        (&json!("s-1"), &json!(""))
    );

    // The user still has all of it, and can delete it.
    let read = on(&sup, fx, "chat/read", PROJECT_CHAT).unwrap();
    assert_eq!(read["blocks"].as_array().unwrap().len(), 3);
    on(&sup, fx, "chat/delete", PROJECT_CHAT).unwrap();
    assert!(!dir(fx).exists());
    assert_eq!(open(&sup, fx, false)["isThere"], false);
    println!("test a_conversation_goes_on_until_a_pause ... ok");
}

pub fn a_cancel_ends_the_answer() {
    let fx = &Fixture::new();
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let asking = {
        let (sup, repo) = (sup.clone(), fx.repo.clone());
        std::thread::spawn(move || {
            let params = json!({ "repoPath": repo, "id": PROJECT_CHAT, "prompt": WAIT_PROMPT });
            call(&sup, "agent/prompt", &params)
        })
    };
    let start = Instant::now();
    // At any moment, also while its agent starts.
    while !asking.is_finished() {
        assert!(start.elapsed() < STALL_LIMIT, "the cancel is lost");
        on(&sup, fx, "agent/cancel", PROJECT_CHAT).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = asking.join().unwrap();
    assert!(
        ask(&sup, fx, PROJECT_CHAT)["memory"].is_string(),
        "it goes on"
    );
    println!("test a_cancel_ends_the_answer ... ok");
}

pub fn a_message_may_be_about_one_goal() {
    let fx = &project();
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan() });
    call(&sup, "team/start", &start).unwrap();
    on_goal(&sup, "team/stop", &json!({})).unwrap();
    let heard = |more: &Value| {
        let mut params = json!({ "repoPath": fx.repo, "id": PROJECT_CHAT,
            "prompt": HEARD_PROMPT });
        let more = more.as_object().unwrap().clone();
        params.as_object_mut().unwrap().extend(more);
        let turn = call(&sup, "agent/prompt", &params).unwrap();
        turn["text"].as_str().unwrap().to_owned()
    };
    let about = heard(&json!({ "goal": "goal-1" }));
    for part in [
        "\"Answer everywhere\" is stopped",
        "- task after (",
        "waits for first",
    ] {
        assert!(about.contains(part), "{part}: {about}");
    }
    assert!(!about.contains(SECRET), "no test's code: {about}");
    // The next message is about all of the project again.
    assert_eq!(heard(&json!({})), HEARD_PROMPT);
    println!("test a_message_may_be_about_one_goal ... ok");
}

/// `saved_chats_days = 0`.
pub fn without_saved_chats_no_text_stays() {
    let fx = &Fixture::new();
    let sup = fx.supervisor_with(
        &std::env::current_exe().unwrap(),
        &json!({ "saved_chats_days": 0 }),
        &json!({}),
    );
    open(&sup, fx, true);
    say(&sup, fx, 1, "user", "a secret question");
    let told = prompt(&sup, fx, TOLD_PROMPT).unwrap();
    assert!(told.contains("a secret question"), "{told}");
    let again = ask(&sup, fx, PROJECT_CHAT);
    assert_eq!(
        (&again["resumed"], &again["memory"]),
        (&Value::Null, &json!(""))
    );
    for kept in [REMEMBER_PROMPT, "a secret question"] {
        let texts = texts(&fx.data);
        assert!(!texts.iter().any(|text| text.contains(kept)), "{kept}");
    }
    let read = on(&sup, fx, "chat/read", PROJECT_CHAT).unwrap();
    assert_eq!(read["blocks"][0]["text"], "a secret question");
    println!("test without_saved_chats_no_text_stays ... ok");
}
