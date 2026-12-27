//! `review/explain` end to end, on the fake driver: the question waits for
//! the agent's turn, can be cancelled until then, runs in Plan mode, and a
//! plain explanation is served from the cache the second time.

use std::path::PathBuf;

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::{CANCEL_DELAY, Fixture, WAIT_PROMPT, call, start_agent};

/// What the fake driver answers to an explanation, after `mode=<mode>`.
pub const EXPLAIN_ANSWER: &str = "It now returns 43.";
const LIB: &str = "src/lib.rs";
const NEW_LIB: &str = "pub fn answer() -> u32 {\n    43\n}\n";

pub fn explanations_wait_for_the_turn_and_are_cached(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let worktree = worktree_of(&sup, fx, &id);
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    std::fs::write(worktree.join(LIB), NEW_LIB).unwrap();
    let prepared = match call(
        &sup,
        "review/prepare",
        &json!({ "repoPath": fx.repo, "id": id }),
    ) {
        Ok(prepared) => prepared,
        Err(why) => return skip(&sup, fx, &id, &why),
    };
    let ask = |request: &str, question: Option<&str>| {
        let mut params = json!({
            "repoPath": fx.repo, "id": id,
            "base": prepared["base"], "head": prepared["head"],
            "path": LIB, "qualname": "answer", "kind": "fn",
            "title": "answer · L1–3", "facts": "Added. Used by 0 symbols.",
            "request": request,
        });
        if let Some(question) = question {
            params["question"] = json!(question);
        }
        params
    };
    let first = match call(&sup, "review/explain", &ask("r-1", None)) {
        Ok(first) => first,
        Err(why) => return skip(&sup, fx, &id, &why),
    };
    assert_eq!(
        first["text"],
        format!("mode=\"plan\" {EXPLAIN_ANSWER}"),
        "{first}"
    );
    assert_eq!(first["cached"], false);
    let again = call(&sup, "review/explain", &ask("r-2", None)).unwrap();
    assert_eq!(
        (&again["text"], &again["cached"]),
        (&first["text"], &json!(true))
    );
    let reply = call(&sup, "review/explain", &ask("r-3", Some("Why 43?"))).unwrap();
    assert_eq!(
        reply["cached"], false,
        "a reply is never served from the cache"
    );

    let busy = {
        let (sup, repo, id) = (sup.clone(), fx.repo.clone(), id.clone());
        std::thread::spawn(move || {
            call(
                &sup,
                "agent/prompt",
                &json!({ "repoPath": repo, "id": id, "prompt": WAIT_PROMPT }),
            )
        })
    };
    std::thread::sleep(CANCEL_DELAY);
    let queued = {
        let (sup, params) = (sup.clone(), ask("r-4", Some("And now?")));
        std::thread::spawn(move || call(&sup, "review/explain", &params))
    };
    std::thread::sleep(CANCEL_DELAY);
    let cancel = call(&sup, "review/explain_cancel", &json!({ "request": "r-4" })).unwrap();
    assert_eq!(cancel["cancelled"], true);
    call(
        &sup,
        "agent/cancel",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    busy.join().unwrap().unwrap();
    let err = queued.join().unwrap().expect_err("cancelled while waiting");
    assert!(err.contains("cancelled before its turn started"), "{err}");
    let gone = call(&sup, "review/explain_cancel", &json!({ "request": "r-4" })).unwrap();
    assert_eq!(gone["cancelled"], false);
    stop(&sup, fx, &id);
    println!("test explanations_wait_for_the_turn_and_are_cached ... ok");
}

fn worktree_of(sup: &Supervisor, fx: &Fixture, id: &str) -> PathBuf {
    let list = call(sup, "agent/list", &Value::Null).unwrap();
    let agent = list["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == id)
        .unwrap_or_else(|| panic!("agent {id} in {list} ({})", fx.repo.display()));
    PathBuf::from(agent["worktree"].as_str().unwrap())
}

/// Checks that `why` only says that the git reader or the indexer helper is
/// not available where the test runs (git below the reader's floor, helper
/// not built).
pub fn assert_unavailable(why: &str) {
    assert!(
        why.contains("version floor") || why.contains("indexer") || why.contains("bwrap"),
        "{why}"
    );
}

fn skip(sup: &Supervisor, fx: &Fixture, id: &str, why: &str) {
    assert_unavailable(why);
    println!("skipped explanations_wait_for_the_turn_and_are_cached: {why}");
    stop(sup, fx, id);
}

fn stop(sup: &Supervisor, fx: &Fixture, id: &str) {
    call(sup, "agent/stop", &json!({ "repoPath": fx.repo, "id": id })).unwrap();
}
