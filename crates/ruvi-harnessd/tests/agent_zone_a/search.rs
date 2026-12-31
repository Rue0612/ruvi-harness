//! `review/search` end to end, on the fake driver: the AI that looks for
//! problems gets the change as text in an empty zone, asked once and paid once.

use std::path::Path;

use serde_json::{Value, json};

use super::explain::{skip, worktree_of};
use super::{BACKEND, Fixture, PRIVATE_ENV, USAGE_TOKENS, call, start_agent};

/// How the daemon's question starts.
pub const SEARCH_PROMPT_START: &str = "You are looking for mistakes";
const LIB: &str = "src/half.rs";
const NEW_LIB: &str = "pub fn half(n: u32) -> u32 {\n    n / 3\n}\n";

/// How many files under `dir` have something to read. The sandbox lays empty
/// covers over the names it protects in a work directory, such as `.git`.
fn readable(dir: &Path) -> usize {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => readable(&entry.path()),
            _ => usize::from(std::fs::read(entry.path()).is_ok_and(|text| !text.is_empty())),
        })
        .sum()
}

/// What the fake driver answers to it: what it can reach, on the changed line.
pub fn answer(prompt: &str, mode: &Value) -> String {
    let project = std::env::var(PRIVATE_ENV).unwrap_or_default();
    format!(
        "{LIB}:2: mode {}, {} files, {} of the project, told the change {}.",
        mode.as_str().unwrap_or_default(),
        readable(Path::new(".")),
        readable(Path::new(&project)),
        prompt.contains("   2 +    n / 3"),
    )
}

pub fn another_ai_gets_only_text_and_is_paid_once(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let worktree = worktree_of(&sup, fx, &id);
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    std::fs::write(worktree.join(LIB), NEW_LIB).unwrap();
    std::fs::write(worktree.join("service.toml"), "key = \"plainwordsonly\"\n").unwrap();
    let agent = json!({ "repoPath": fx.repo, "id": id });
    let prepared = match call(&sup, "review/prepare", &agent) {
        Ok(prepared) => prepared,
        Err(why) => return skip(&sup, fx, &id, &why),
    };
    let params = json!({
        "repoPath": fx.repo, "id": id, "agent": BACKEND,
        "base": prepared["base"], "head": prepared["head"],
    });
    // A secret with no form that gives it away, but the project's `.env` has it.
    let env = fx.repo.join(".env");
    std::fs::write(&env, "SERVICE_TOKEN=plainwordsonly\n").unwrap();
    let plan = match call(&sup, "review/search_plan", &params) {
        Ok(plan) => plan,
        Err(why) => {
            std::fs::remove_file(&env).unwrap();
            return skip(&sup, fx, &id, &why);
        }
    };
    assert_eq!((&plan["read"], &plan["total"]), (&json!(1), &json!(1)));
    assert_eq!(plan["secret"], 1, "{plan}");
    assert!(plan["tokens"].as_u64().unwrap() > 0, "{plan}");
    assert_eq!(plan["agents"][0]["id"], BACKEND);
    assert_eq!(plan["agents"][0]["wrote"], true);

    let first = call(&sup, "review/search", &params).unwrap();
    let finding = &first["findings"][0];
    assert_eq!(
        finding["text"],
        "mode plan, 0 files, 0 of the project, told the change true."
    );
    assert_eq!(finding["node"], format!("sym:{LIB}:half:fn"));
    assert_eq!(first["turnUsage"]["tokens"], USAGE_TOKENS);

    let again = call(&sup, "review/search", &params).unwrap();
    assert_eq!(again["findings"], first["findings"]);
    assert_eq!(again["turnUsage"], Value::Null, "nothing is paid twice");
    let left = std::fs::read_dir(fx.data.join("search")).map_or(0, Iterator::count);
    assert_eq!(left, 0, "no zone stays");
    std::fs::remove_file(&env).unwrap();
    call(&sup, "agent/stop", &agent).unwrap();
    println!("test another_ai_gets_only_text_and_is_paid_once ... ok");
}
