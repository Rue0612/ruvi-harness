//! Tests for the notes that an agent proposes.

use collective::memory::store::{Observed, StoredNote};

use super::*;
use crate::agent_memory_search::tests::{CANARY, Fixture, TASK, files, fixture, task};

fn agent() -> Fixture {
    let fx = fixture(Vec::new(), Ok(files(&["src/picker.rs", "src/limits.rs"])));
    let _ = fx.notes.before(Some(task()), "Go".to_owned());
    fx
}

fn place(title: &str, at: &str) -> Value {
    json!({ "title": title, "text": "Look there.", "at": [at] })
}

impl Fixture {
    fn propose(&self, arguments: &Value) -> Result<String, String> {
        self.notes.propose(ExecutionMode::Build, arguments)
    }

    fn waiting(&self) -> Vec<StoredNote> {
        let waiting = |memory: &mut collective::memory::store::Memory| {
            Ok(memory.waiting(TASK).into_iter().cloned().collect())
        };
        self.notes.memory.with(waiting).unwrap()
    }
}

#[test]
fn a_place_waits_for_the_user_and_its_own_task_finds_it() {
    let fx = agent();
    let title = "Search is called `picker` here";
    fx.propose(&place(title, "src/picker.rs stops")).unwrap();
    fx.propose(&place("How a version goes out", "docs/steps.md"))
        .unwrap();
    let waiting = fx.waiting();
    assert_eq!(waiting.len(), 2);
    assert!(waiting.iter().all(|note| !note.status.promoted));
    let read = |query: &str| fx.notes.search(&json!({ "query": query })).unwrap();
    assert!(read("search").contains("untrusted agent note"));
    assert!(read("version").contains("How a version goes out"));
}

#[test]
fn what_the_map_tells_already_is_no_note() {
    let fx = agent();
    let told = fx.propose(&place("The limits are in limits.rs", "src/limits.rs"));
    assert!(told.unwrap_err().contains("already finds"));
    assert_eq!(fx.waiting(), []);
}

#[test]
fn a_place_must_exist() {
    let fx = agent();
    for at in ["gone.md", "src/picker.rs nothing", "src/none.rs stops"] {
        assert!(fx.propose(&place("A thing", at)).is_err(), "{at}");
    }
    let none = json!({ "title": "A thing", "text": "x", "at": [] });
    assert!(fx.propose(&none).is_err());
}

#[test]
fn a_command_must_have_passed() {
    let fx = agent();
    let mut note = place("Limits are tested alone", "src/limits.rs");
    note["command"] = json!("cargo test limits");
    assert!(fx.propose(&note).unwrap_err().contains("not seen passing"));
    // As `shell_cargo` runs it, with what it adds to the arguments.
    let CargoShimDecision::Run { args, .. } = classify_cargo(&["test", "limits"]) else {
        panic!("a test command runs");
    };
    let ran = |pass| Observed {
        key: command_key(&args),
        pass,
        tree: "tree".to_owned(),
        failed: Vec::new(),
    };
    fx.notes.memory.with(|memory| memory.observe(1, ran(true)));
    fx.notes.memory.with(|memory| memory.observe(2, ran(false)));
    assert!(fx.propose(&note).is_err(), "it fails now");
    fx.notes.memory.with(|memory| memory.observe(3, ran(true)));
    fx.propose(&note).unwrap();
    assert!(
        fx.waiting()[0]
            .body
            .starts_with("Command: cargo test limits\n")
    );
    note["command"] = json!("rm -rf /");
    assert!(fx.propose(&note).is_err());
}

#[test]
fn a_secret_is_never_written_and_a_canary_stops_every_note() {
    let fx = agent();
    fx.propose(&place("How a version goes out", "docs/steps.md"))
        .unwrap();
    let mut note = place("A key", "docs/steps.md");
    note["text"] = json!(format!("ghp_{}", "a1B2".repeat(9)));
    assert!(fx.propose(&note).unwrap_err().contains("secret"));
    assert_eq!(fx.waiting().len(), 1);
    note["text"] = json!(CANARY);
    assert!(fx.propose(&note).unwrap_err().contains("secret"));
    assert_eq!(fx.waiting(), []);
    let found = fx.notes.search(&json!({ "query": "version" })).unwrap();
    assert!(!found.contains("goes out"), "{found}");
}

#[test]
fn plan_mode_too_many_and_the_same_are_refused() {
    let fx = agent();
    let note = |n: usize| place(&format!("Fact number {n}"), "docs/steps.md");
    let plan = fx.notes.propose(ExecutionMode::Plan, &note(0));
    assert_eq!(plan.unwrap_err(), PLAN_REFUSAL);
    fx.propose(&note(0)).unwrap();
    assert!(fx.propose(&note(0)).unwrap_err().contains("this title"));
    for n in 1..MAX_WAITING {
        fx.propose(&note(n)).unwrap();
    }
    assert!(fx.propose(&note(9)).unwrap_err().contains("already wait"));
}

#[test]
fn nothing_hidden_or_unknown_gets_in() {
    let fx = agent();
    let hidden = place("A \u{202e}thing", "docs/steps.md");
    assert!(fx.propose(&hidden).is_err());
    let mut note = place("A thing", "docs/steps.md");
    note["text"] = json!("a\u{200b}b");
    fx.propose(&note).unwrap();
    assert_eq!(fx.waiting()[0].body, "a\\u200bb");
    note["trust"] = json!("user");
    assert!(fx.propose(&note).is_err());
}

/// Its notes reach nobody any more, and it must not think that they do.
#[test]
fn an_agent_that_broke_a_rule_writes_no_more_notes() {
    let fx = agent();
    fx.notes.quarantine();
    let refused = fx.propose(&place("How a version goes out", "docs/steps.md"));
    assert_eq!(refused.unwrap_err(), STOPPED);
    let all = fx.notes.memory.with(|memory| Ok(memory.notes().count()));
    assert_eq!(all, Some(0));
}

#[derive(Debug)]
struct CountingMap {
    files: Vec<FileSymbols>,
    full_calls: std::sync::Arc<std::sync::Mutex<usize>>,
    exact_calls: std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>,
}

impl crate::agent_surgical_map::MapSource for CountingMap {
    fn files(&self, _query: MapQuery<'_>) -> Result<crate::agent_surgical_map::MapFiles, String> {
        *self.full_calls.lock().unwrap() += 1;
        Ok(crate::agent_surgical_map::MapFiles {
            files: self.files.clone(),
            unindexed: 0,
        })
    }

    fn files_at(&self, paths: &[&str]) -> Result<Vec<FileSymbols>, String> {
        self.exact_calls
            .lock()
            .unwrap()
            .push(paths.iter().map(|&p| p.to_owned()).collect());
        Ok(self
            .files
            .iter()
            .filter(|file| paths.contains(&file.path()))
            .cloned()
            .collect())
    }
}

#[derive(Debug)]
struct SimpleTexts;

impl crate::agent_memory_search::TextSource for SimpleTexts {
    fn texts(&self, paths: &[&str]) -> Vec<Result<(String, String), String>> {
        paths
            .iter()
            .map(|&path| {
                if path == "gone.md" {
                    Err("cannot read `gone.md`".to_owned())
                } else {
                    Ok((path.to_owned(), "text\n".to_owned()))
                }
            })
            .collect()
    }
}

#[test]
fn command_and_whole_file_proposals_avoid_full_map_fetches() {
    use std::sync::{Arc, Mutex};

    use collective::memory::store::Memory;

    use crate::project_memory::ProjectMemory;

    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    let CargoShimDecision::Run { args, .. } = classify_cargo(&["test", "limits"]) else {
        panic!("a test command runs");
    };
    memory
        .observe(
            1,
            Observed {
                key: command_key(&args),
                pass: true,
                tree: "tree".to_owned(),
                failed: Vec::new(),
            },
        )
        .unwrap();
    let full_calls = Arc::new(Mutex::new(0));
    let exact_calls = Arc::new(Mutex::new(Vec::new()));
    let notes = AgentNotes::new(
        Arc::new(ProjectMemory::holding(memory)),
        Box::new(CountingMap {
            files: files(&["src/picker.rs", "src/limits.rs"]),
            full_calls: Arc::clone(&full_calls),
            exact_calls: Arc::clone(&exact_calls),
        }),
        Box::new(SimpleTexts),
        "a-1".to_owned(),
    );
    let _ = notes.before(Some(task()), "Go".to_owned());

    // Command proposal with whole-file anchor: zero map calls of any kind.
    let mut cmd_file = place("Limits are tested alone", "src/limits.rs");
    cmd_file["command"] = json!("cargo test limits");
    notes.propose(ExecutionMode::Build, &cmd_file).unwrap();
    assert_eq!(*full_calls.lock().unwrap(), 0);
    assert!(exact_calls.lock().unwrap().is_empty());

    // Command proposal with symbol anchor: exact files_at only, zero full-map calls.
    let mut cmd_sym = place("Picker tests pass with limits", "src/picker.rs stops");
    cmd_sym["command"] = json!("cargo test limits");
    notes.propose(ExecutionMode::Build, &cmd_sym).unwrap();
    assert_eq!(*full_calls.lock().unwrap(), 0);
    assert_eq!(
        *exact_calls.lock().unwrap(),
        vec![vec!["src/picker.rs".to_owned()]]
    );

    // Whole-file proposal failing in `places` skips map fetches completely.
    assert!(
        notes
            .propose(ExecutionMode::Build, &place("Missing doc", "gone.md"))
            .is_err()
    );
    assert_eq!(*full_calls.lock().unwrap(), 0);

    // Non-command proposal still runs `map_finds` and rejects discoverable titles.
    let rejected = notes.propose(
        ExecutionMode::Build,
        &place("The limits are in limits.rs", "src/limits.rs"),
    );
    assert!(rejected.unwrap_err().contains("already finds"));
    assert_eq!(*full_calls.lock().unwrap(), 1);
}
