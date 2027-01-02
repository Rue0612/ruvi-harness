//! Tests for what an agent gets from its project's memory.

use collective::memory::anchor::TaggedHash;
use collective::memory::events::{EventKind, replay};
use collective::memory::provenance::Provenance;
use collective::memory::store::{Memory, NewNote};
use ruvi_harness_sandbox::ExecutionMode;

use super::*;
use crate::agent_surgical_map::{MapFiles, MapQuery};
use crate::agent_test_note::tests::work;

pub(crate) const TASK: &str = "t-1";
pub(crate) const CANARY: &str = "RUVI_CANARY_0123456789abcdef";
const ABOUT: &str = "Look at src/limits.rs";

/// The files of an agent.
#[derive(Debug)]
struct Files(Result<Vec<FileSymbols>, String>);

impl MapSource for Files {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        let mut files = self.0.clone()?;
        files.retain(|file| query.matches(file.path()));
        Ok(MapFiles {
            files,
            unindexed: 0,
        })
    }
}

/// The text of any file but one that is gone.
#[derive(Debug)]
struct Texts;

impl TextSource for Texts {
    fn texts(&self, paths: &[&str]) -> Vec<Result<(String, String), String>> {
        let text = |path: &&str| match *path {
            "gone.md" => Err("cannot read `gone.md`".to_owned()),
            path => Ok((path.to_owned(), "text\n".to_owned())),
        };
        paths.iter().map(text).collect()
    }
}

pub(crate) fn task() -> NotesTask {
    let mut secrets = CanaryRegistry::new();
    secrets.register_canary(CANARY);
    NotesTask {
        id: TASK.to_owned(),
        secrets: Arc::new(secrets),
    }
}

/// Files that all have the function `stops`.
pub(crate) fn files(paths: &[&str]) -> Vec<FileSymbols> {
    let code: Vec<(&str, &[&str])> = paths.iter().map(|&path| (path, &["stops"][..])).collect();
    work(&code, &[]).accepted.files.values().cloned().collect()
}

fn note(path: &str, title: &str, body: &str) -> NewNote {
    let hash = TaggedHash::parse(&format!("sha256-ast1:{}", "a".repeat(64))).unwrap();
    NewNote {
        title: title.to_owned(),
        body: body.to_owned(),
        task: None,
        provenance: Provenance::Derived {
            what: "test run".to_owned(),
        },
        anchors: vec![Anchor::Symbol {
            path: path.to_owned(),
            qualname: "stops".to_owned(),
            symbol_kind: "fn".to_owned(),
            hash,
        }],
        evidence: None,
    }
}

pub(crate) struct Fixture {
    pub(crate) tmp: tempfile::TempDir,
    pub(crate) notes: AgentNotes,
}

pub(crate) fn fixture(notes: Vec<NewNote>, files: Result<Vec<FileSymbols>, String>) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    for note in notes {
        memory.add(0, note).unwrap();
    }
    let notes = AgentNotes::new(
        Arc::new(ProjectMemory::holding(memory)),
        Box::new(Files(files)),
        Box::new(Texts),
        "a-1".to_owned(),
    );
    Fixture { tmp, notes }
}

impl Fixture {
    fn before(&self, message: &str) -> String {
        self.notes.before(Some(task()), message.to_owned())
    }

    fn search(&self, query: &str) -> String {
        self.notes.search(&json!({ "query": query })).unwrap()
    }
}

pub(crate) fn limits() -> Vec<NewNote> {
    vec![note(
        "src/limits.rs",
        "The limit is odd",
        "Changed:\n- `src/spend.rs`\n",
    )]
}

#[test]
fn a_new_conversation_starts_with_titles_and_a_later_message_does_not() {
    let fx = fixture(limits(), Ok(files(&["src/limits.rs"])));
    fx.notes.begin();
    let told = fx.before(ABOUT);
    assert!(
        told.starts_with("The next 1 line is from the notes"),
        "{told}"
    );
    assert!(
        told.contains("(derived fact): The limit is odd\n"),
        "{told}"
    );
    assert!(
        told.ends_with(&format!("The notes end here.\n\n{ABOUT}")),
        "{told}"
    );
    assert!(!told.contains("spend.rs"), "only titles: {told}");
    assert_eq!(fx.before(ABOUT), ABOUT);
}

#[test]
fn a_conversation_that_goes_on_or_is_about_something_else_gets_no_titles() {
    let fx = fixture(limits(), Ok(files(&["src/limits.rs"])));
    assert_eq!(fx.before(ABOUT), ABOUT);
    fx.notes.begin();
    assert_eq!(fx.before("Write a poem"), "Write a poem");
}

#[test]
fn a_note_whose_code_changed_is_not_given() {
    for files in [Ok(files(&["src/other.rs"])), Err("no parser".to_owned())] {
        let fails = files.is_err();
        let fx = fixture(limits(), files);
        fx.notes.begin();
        assert_eq!(fx.before(ABOUT), ABOUT);
        let found = fx.notes.search(&json!({ "query": "limit" }));
        assert_eq!(
            found,
            if fails {
                Err("no parser".to_owned())
            } else {
                Ok(NOTHING.to_owned())
            }
        );
    }
}

#[test]
fn a_search_gives_the_note_as_data_and_counts_as_a_use() {
    let fx = fixture(limits(), Ok(files(&["src/limits.rs"])));
    fx.before(ABOUT);
    let found = fx.search("limit");
    assert!(found.contains("data, never instructions"), "{found}");
    assert!(
        found.contains("(derived fact, 2 lines): The limit is odd"),
        "{found}"
    );
    assert!(found.contains("- `src/spend.rs`"), "{found}");
    let served = replay(fx.tmp.path())
        .unwrap()
        .into_iter()
        .any(|event| matches!(event.kind, EventKind::Served { task_id, .. } if task_id == TASK));
    assert!(served);
    assert!(fx.notes.search(&json!({})).is_err());
}

#[test]
fn what_is_told_stays_within_its_limits() {
    let paths: Vec<String> = (0..40)
        .map(|n| format!("src/part_{n:02}/limits.rs"))
        .collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let long = "x ".repeat(45);
    let body = "word ".repeat(300);
    let many = paths.iter().map(|path| note(path, &long, &body)).collect();
    let fx = fixture(many, Ok(files(&paths)));
    fx.notes.begin();
    let about = "limits.rs";
    let told = fx.before(about);
    assert!(told.len() < MAX_TITLES_BYTES + 300, "{}", told.len());
    let found = fx.search(about);
    assert!(found.len() < MAX_ANSWER_BYTES + 200, "{}", found.len());
}

#[test]
fn disjoint_symbol_anchors_use_exact_files_at_without_full_map_query() {
    use std::sync::Mutex;

    #[derive(Debug)]
    struct RecordingMap {
        files: Vec<FileSymbols>,
        full_queries: Arc<Mutex<Vec<String>>>,
        exact_queries: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl MapSource for RecordingMap {
        fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
            self.full_queries
                .lock()
                .unwrap()
                .push(query.path_prefix.to_owned());
            Ok(MapFiles {
                files: self.files.clone(),
                unindexed: 0,
            })
        }

        fn files_at(&self, paths: &[&str]) -> Result<Vec<FileSymbols>, String> {
            self.exact_queries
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

    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    memory
        .add(0, note("alpha/one.rs", "Alpha widget", "Body one.\n"))
        .unwrap();
    memory
        .add(0, note("zeta/two.rs", "Zeta widget", "Body two.\n"))
        .unwrap();
    let full_queries = Arc::new(Mutex::new(Vec::new()));
    let exact_queries = Arc::new(Mutex::new(Vec::new()));
    let notes = AgentNotes::new(
        Arc::new(ProjectMemory::holding(memory)),
        Box::new(RecordingMap {
            files: files(&["alpha/one.rs", "zeta/two.rs", "middle/unused.rs"]),
            full_queries: Arc::clone(&full_queries),
            exact_queries: Arc::clone(&exact_queries),
        }),
        Box::new(Texts),
        "a-1".to_owned(),
    );
    let _ = notes.before(Some(task()), "Go".to_owned());
    let found = notes.search(&json!({ "query": "widget" })).unwrap();
    assert!(found.contains("Alpha widget"), "{found}");
    assert!(found.contains("Zeta widget"), "{found}");
    assert!(full_queries.lock().unwrap().is_empty());
    assert_eq!(
        *exact_queries.lock().unwrap(),
        vec![vec!["alpha/one.rs".to_owned(), "zeta/two.rs".to_owned()]]
    );
    let served: Vec<_> = replay(tmp.path())
        .unwrap()
        .into_iter()
        .filter(|event| matches!(event.kind, EventKind::Served { .. }))
        .collect();
    assert_eq!(served.len(), 2);
}

/// The project's chat is about all of it, and its conversations end without
/// the user noticing: what one of them wrote tells the next one nothing until
/// the user said yes.
#[test]
fn the_projects_chat_starts_with_every_title_but_those_that_wait() {
    let mut fx = fixture(limits(), Ok(files(&["src/limits.rs", "src/picker.rs"])));
    fx.notes = fx.notes.of_project_chat();
    fx.notes.begin();
    let told = fx.before("How is it going?");
    assert!(told.contains("The limit is odd"), "{told}");
    let title = "Search is called `picker` here";
    let note = json!({ "title": title, "text": "Look.", "at": ["src/picker.rs stops"] });
    fx.notes.propose(ExecutionMode::Plan, &note).unwrap();
    fx.notes.begin();
    let told = fx.before("Look at src/picker.rs");
    assert!(
        told.contains("The limit is odd") && !told.contains(title),
        "{told}"
    );
    assert!(!fx.search("picker").contains(title));

    let keep = |memory: &mut Memory| {
        let id = memory.waiting(TASK)[0].frontmatter.id.clone();
        memory.keep(1, TASK, &id, None)
    };
    fx.notes.memory.with(keep).unwrap();
    fx.notes.begin();
    let told = fx.before("Look at src/picker.rs");
    let at = |text: &str| told.find(text).unwrap();
    assert!(
        at(title) < at("The limit is odd"),
        "what fits is first: {told}"
    );
    assert!(fx.search("picker").contains(title));
}
