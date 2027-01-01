//! The window of a project's notes against a fake Ruvi and a fake daemon.

use std::fs;
use std::path::Path;

use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;

use super::*;
use crate::test_daemon::{Ruvi, serve};

const VIEW: u64 = 5;
const REVIEW: u64 = 7;
/// The window of a whole note.
const WHOLE: u64 = 9;

fn note(id: &str, title: &str, agent: Option<&str>) -> Value {
    json!({
        "id": id, "title": title, "text": format!("Text of {id}."), "at": ["src/a.rs open"],
        "agent": agent, "chat": agent.map(|name| format!("chat-{name}")),
        "atMs": now() * 1000, "quarantined": false, "goesIn": null,
    })
}

fn three() -> Value {
    let mut bad = note("n1", "A bad one", Some("claude-2"));
    bad["quarantined"] = json!(true);
    let good = note("n3", "The picker", Some("claude-1"));
    json!({ "notes": [good, note("n2", "A test failed", None), bad] })
}

/// A daemon in `dir` that gives the answers of each method in turn, and the
/// last one from then on. Returns what it was asked.
fn daemon(dir: &Path, answers: &[(&'static str, Value)]) -> Arc<Mutex<Vec<Value>>> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (asked, answers) = (Arc::clone(&calls), Mutex::new(answers.to_vec()));
    serve(dir.join(DEFAULT_SOCKET_NAME), move |request| {
        asked.lock().unwrap().push(request.clone());
        let mut answers = answers.lock().unwrap();
        let its = |(method, _): &(&str, Value)| request["method"] == *method;
        let at = answers.iter().position(its).unwrap();
        let more = answers[at + 1..].iter().any(its);
        let answer = answers[at].1.clone();
        if more {
            answers.remove(at);
        }
        Some(json!({ "id": request["id"], "result": answer }))
    });
    calls
}

struct Rig {
    dir: tempfile::TempDir,
    ruvi: Ruvi,
    view: NotesView,
    calls: Arc<Mutex<Vec<Value>>>,
}

impl Rig {
    fn new(answers: &[(&'static str, Value)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let calls = daemon(dir.path(), answers);
        let view = NotesView::default();
        view.files.keep_in(dir.path());
        Self {
            ruvi: Ruvi::new(),
            view,
            calls,
            dir,
        }
    }

    async fn open(&mut self) -> Value {
        let (view, host) = (self.view.clone(), self.ruvi.host.clone());
        let of = Project {
            root: "/p".into(),
            socket: self.dir.path().join("daemon.sock").into(),
            keys: KeysConfig::default(),
        };
        tokio::spawn(async move { view.show(&host, of, None).await });
        self.opened().await
    }

    async fn opened(&mut self) -> Value {
        let answer = json!({ "view": VIEW });
        let opened = self.ruvi.take(methods::UI_OPEN, &answer).await;
        while self.view.lock().is_none() {
            tokio::task::yield_now().await;
        }
        opened
    }

    fn key(&self, action: &str, line: usize) {
        let key = json!({ "view": VIEW, "action": action, "line": line });
        assert!(self.view.key(&self.ruvi.host, &key));
    }

    async fn drawn(&mut self) -> Value {
        let page = self.ruvi.take(methods::UI_UPDATE, &Value::Null).await;
        while self.view.lock().as_ref().is_some_and(|open| open.busy) {
            tokio::task::yield_now().await;
        }
        page
    }

    /// Presses the key that opens the first note as text, and returns its
    /// file and the text that Ruvi shows.
    async fn edit(&mut self) -> (PathBuf, String) {
        self.key(EDIT, 0);
        let answer = json!({ "review": REVIEW });
        let review = self.ruvi.take(methods::REVIEW_PROPOSE, &answer).await;
        assert_eq!(review["list"], "change");
        self.ruvi.take(methods::REVIEW_FOCUS, &Value::Null).await;
        self.ruvi.take(methods::UI_CLOSE, &Value::Null).await;
        assert!(self.view.lock().is_none());
        let change = &review["changes"][0];
        let file = Path::new(change["path"].as_str().unwrap()).to_owned();
        (
            file,
            change["edits"][0]["text"].as_str().unwrap().to_owned(),
        )
    }

    fn finish(&self, more: &Value) {
        let mut params = json!({ "review": REVIEW });
        params["applied"] = more.clone();
        assert!(self.view.resolved(&self.ruvi.host, &params));
    }
}

fn has_text(page: &Value, text: &str) -> bool {
    page["lines"].to_string().contains(text)
}

#[tokio::test]
async fn each_title_has_its_text_under_the_list() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    let page = rig.open().await;
    assert_eq!(page["selectable"], json!([0, 1, 2]));
    assert!(has_text(&page, "claude-1") && has_text(&page, "the harness"));
    assert!(has_text(&page, "not used"));
    let details = page["details"].as_array().unwrap();
    assert_eq!(details.len(), 3);
    assert_eq!(details[0]["lines"][0][0]["text"], "Text of n3.");
    assert_eq!(details[0]["lines"][1][0]["text"], "at src/a.rs open");
    assert_eq!(details[2]["lines"][0][0]["text"], WHY);
}

const WHY: &str = "No agent gets this note: the one that wrote it broke a rule.";

#[tokio::test]
async fn a_note_goes_only_after_a_yes() {
    let left = json!({ "notes": [note("n2", "A test failed", None)] });
    let mut rig = Rig::new(&[
        ("memory/notes", three()),
        ("memory/forget", json!({ "forgotten": ["n3"] })),
        ("memory/notes", left),
    ]);
    rig.open().await;
    rig.key(DELETE, 0);
    let asked = rig.ruvi.take(methods::UI_CONFIRM, &json!({})).await;
    assert_eq!(asked["defaultId"], "keep");
    assert!(asked["message"].as_str().unwrap().contains("The picker"));
    rig.drawn().await;
    assert_eq!(rig.calls.lock().unwrap().len(), 1, "no answer is a no");

    rig.key(DELETE, 0);
    let yes = json!({ "choice": DELETE });
    rig.ruvi.take(methods::UI_CONFIRM, &yes).await;
    let page = rig.drawn().await;
    assert!(!has_text(&page, "The picker") && has_text(&page, "A test failed"));
    let forgot = rig.calls.lock().unwrap()[1].clone();
    assert_eq!(forgot["params"]["ids"], json!(["n3"]));
}

#[tokio::test]
async fn words_leave_only_the_notes_that_have_them() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    rig.open().await;
    rig.key(FIND, 1);
    let page = rig.drawn().await;
    assert_eq!(
        (&page["field"]["at"], &page["cursor"]),
        (&json!(0), &json!(2))
    );
    let text = json!({ "view": VIEW, "text": "TEXT picker" });
    assert!(rig.view.submitted(&rig.ruvi.host, &text));
    let page = rig.drawn().await;
    assert!(has_text(&page, "1 of 3") && !has_text(&page, "A bad one"));
    assert_eq!(page["selectable"], json!([2]));
    assert!(page["field"].is_null());
    // The line is that of the note, below what was looked for.
    assert_eq!(page["details"][0]["line"], 2);
    let note = rig.view.on(VIEW, |open| open.note(Some(2)).cloned());
    assert_eq!(note.unwrap().unwrap().note.id, "n3");
    rig.key(ALL, 2);
    let page = rig.drawn().await;
    assert_eq!(
        (&page["selectable"], &page["cursor"]),
        (&json!([0, 1, 2]), &json!(0))
    );
}

#[tokio::test]
async fn a_changed_note_goes_to_the_daemon_and_the_window_comes_back() {
    let mut now = note("n4", "The list", Some("claude-1"));
    now["text"] = json!("New.");
    let mut rig = Rig::new(&[
        ("memory/notes", three()),
        ("memory/change", json!({ "id": "n4" })),
        ("memory/notes", json!({ "notes": [now] })),
    ]);
    rig.open().await;
    let (file, text) = rig.edit().await;
    assert_eq!(
        text,
        "Note 1 of 1\nThe picker\n\nText of n3.\nat src/a.rs open\n"
    );
    fs::write(&file, "Note 1 of 1\nThe list\n\nNew.\nat src/a.rs open\n").unwrap();
    rig.finish(&json!([]));
    let page = rig.opened().await;
    assert_eq!(page["cursor"], 0);
    assert!(!file.exists());
    let sent = rig.calls.lock().unwrap()[1]["params"].clone();
    let note = json!({ "id": "n3", "title": "The list", "text": "New.", "at": ["src/a.rs open"] });
    assert_eq!(sent, json!({ "repoPath": "/p", "note": note }));
    let told = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(told["message"], "The note is changed");
}

#[tokio::test]
async fn a_refused_change_opens_again_with_what_the_user_wrote() {
    let mut rig = Rig::new(&[
        ("memory/notes", three()),
        ("memory/change", json!({ "refused": "it has a secret" })),
        ("memory/notes", three()),
    ]);
    rig.open().await;
    let (file, _) = rig.edit().await;
    fs::write(&file, "Note 1 of 1\nMine\n\nWords.\nat src/a.rs open\n").unwrap();
    rig.finish(&json!([]));
    rig.opened().await;
    let told = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert!(
        told["message"]
            .as_str()
            .unwrap()
            .contains("it has a secret")
    );
    let (_, text) = rig.edit().await;
    assert!(text.contains("Mine\n\nWords."), "{text}");
}

/// The user finished without a yes: nothing goes to the daemon, and the window
/// comes back on that note with no change notice.
#[tokio::test]
async fn a_change_left_out_changes_nothing() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    rig.open().await;
    let (file, _) = rig.edit().await;
    rig.finish(&json!([{ "rejectionReasons": [{ "baseLine": 2 }] }]));
    let page = rig.opened().await;
    assert_eq!(page["cursor"], 0);
    assert!(!file.exists());
    let calls = rig.calls.lock().unwrap();
    assert!(calls.iter().all(|c| c["method"] == "memory/notes"));
    assert!(rig.ruvi.is_quiet());
}

/// Closing an edit without changing text skips `memory/change` and reopens
/// Notes on that note with no notice.
#[tokio::test]
async fn an_unchanged_edit_reopens_notes_without_changing() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    rig.open().await;
    let (file, _) = rig.edit().await;
    rig.finish(&json!([]));
    let page = rig.opened().await;
    assert_eq!(page["cursor"], 0);
    assert!(!file.exists());
    let calls = rig.calls.lock().unwrap();
    assert!(calls.iter().all(|c| c["method"] == "memory/notes"));
    assert!(rig.ruvi.is_quiet());
}

#[tokio::test]
async fn reopening_notes_while_open_updates_the_existing_float() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    rig.open().await;
    let (view, host) = (rig.view.clone(), rig.ruvi.host.clone());
    let of = Project {
        root: "/p".into(),
        socket: rig.dir.path().join("daemon.sock").into(),
        keys: KeysConfig::default(),
    };
    tokio::spawn(async move { view.show(&host, of, Some("n2".to_owned())).await });
    let updated = rig.ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], VIEW);
    assert_eq!(updated["cursor"], 1);
    assert_eq!(rig.view.lock().as_ref().unwrap().view, VIEW);
}

#[tokio::test]
async fn a_note_of_the_harness_or_a_stopped_agent_does_not_open() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    rig.open().await;
    for (line, why) in [(1, OWN), (2, STOPPED)] {
        rig.key(EDIT, line);
        let told = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
        assert_eq!(told["message"], why);
        rig.drawn().await;
    }
}

/// The text of each line of a window.
fn lines(page: &Value) -> Vec<String> {
    let text = |line: &Value| {
        let spans = line.as_array().unwrap().iter();
        spans.map(|span| span["text"].as_str().unwrap()).collect()
    };
    page["lines"].as_array().unwrap().iter().map(text).collect()
}

impl Rig {
    /// Presses the key of `action` on `line` of the window `view`, which
    /// gives its place to another one. Returns what that one shows.
    async fn turn(&mut self, (view, next): (u64, u64), action: &str, line: usize) -> Value {
        let key = json!({ "view": view, "action": action, "line": line });
        assert!(self.view.key(&self.ruvi.host, &key));
        let answer = json!({ "view": next });
        let shown = self.ruvi.take(methods::UI_OPEN, &answer).await;
        let closed = self.ruvi.take(methods::UI_CLOSE, &Value::Null).await;
        assert_eq!(closed["view"], view);
        shown
    }
}

#[tokio::test]
async fn a_note_is_read_whole() {
    let long = "A title that is too long for the line it has in the list\u{7}";
    let mut notes = three();
    notes["notes"][0]["title"] = json!(long);
    notes["notes"][0]["text"] = json!("One.\n\nTwo.");
    let mut rig = Rig::new(&[("memory/notes", notes)]);
    let page = rig.open().await;
    assert_eq!(page["keys"][0]["key"], "<CR>");
    assert_eq!(page["keys"][0]["action"], READ);
    rig.view.resized(
        &rig.ruvi.host,
        &json!({ "view": VIEW, "cols": 40, "rows": 20 }),
    );
    let narrow = rig.drawn().await;
    assert!(has_text(&narrow, "…"), "{narrow}");

    let whole = rig.turn((VIEW, WHOLE), READ, 0).await;
    assert_ne!(whole["list"], true);
    let shown = lines(&whole);
    assert_eq!(shown[0], show_hidden(long));
    assert!(shown[1].starts_with("claude-1   "), "{shown:?}");
    assert_eq!(shown[2..], ["", "One.", "", "Two.", "", "at src/a.rs open"]);
}

#[tokio::test]
async fn a_note_that_does_not_open_as_text_is_read_too() {
    let mut notes = three();
    notes["notes"][1]["at"] = json!([]);
    let mut rig = Rig::new(&[("memory/notes", notes)]);
    rig.open().await;
    let own = lines(&rig.turn((VIEW, WHOLE), READ, 1).await);
    assert!(own[1].starts_with("the harness   "), "{own:?}");
    assert_eq!(own[2..], ["", "Text of n2."]);
    rig.turn((WHOLE, VIEW), BACK, 0).await;
    let bad = lines(&rig.turn((VIEW, WHOLE), READ, 2).await);
    assert_eq!(bad[1..3], ["claude-2   not used", WHY]);
}

#[tokio::test]
async fn after_reading_the_list_is_as_it_was() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    rig.open().await;
    rig.key(FIND, 0);
    rig.drawn().await;
    let words = json!({ "view": VIEW, "text": "picker" });
    assert!(rig.view.submitted(&rig.ruvi.host, &words));
    rig.drawn().await;
    // What was looked for and an empty line are above the title.
    let whole = rig.turn((VIEW, WHOLE), READ, 2).await;
    assert_eq!(whole["keys"][0]["key"], "<BS>");
    // No key takes a line of the note for a title.
    for action in [READ, EDIT, DELETE, FIND, ALL] {
        let key = json!({ "view": WHOLE, "action": action, "line": 2 });
        assert!(rig.view.key(&rig.ruvi.host, &key));
    }
    assert!(rig.ruvi.is_quiet());
    let page = rig.turn((WHOLE, VIEW), BACK, 0).await;
    assert_eq!(page["cursor"], 2);
    assert_eq!(lines(&page)[0], "picker  1 of 3");
}

#[tokio::test]
async fn closing_the_list_while_a_note_opens_closes_the_note_too() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    rig.open().await;
    rig.key(READ, 0);
    let asked = rig.ruvi.call().await;
    assert_eq!(asked["method"], methods::UI_OPEN);
    assert!(rig.view.closed(&json!({ "view": VIEW })));
    rig.ruvi
        .host
        .complete(&json!({ "id": asked["id"], "result": { "view": WHOLE } }));
    let closed = rig.ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], WHOLE);
}

#[tokio::test]
async fn a_line_without_a_note_opens_nothing() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    rig.open().await;
    rig.key(READ, 3);
    assert!(rig.ruvi.is_quiet());
}

/// Deletes the notes that the question was about, and no others.
#[tokio::test]
async fn the_notes_of_one_chat_go_together() {
    let mut notes = three();
    notes["notes"][0]["chat"] = json!("chat-claude-2");
    notes["notes"][2]["goesIn"] = json!(3);
    let left = json!({ "notes": [note("n2", "A test failed", None)] });
    let mut rig = Rig::new(&[
        ("memory/notes", notes),
        ("memory/forget", json!({ "forgotten": ["n3", "n1"] })),
        ("memory/notes", left),
    ]);
    let page = rig.open().await;
    let why = page["details"][2]["lines"][1][0]["text"].as_str().unwrap();
    assert!(why.contains("deleted after 3 more days"), "{why}");
    rig.key(DELETE_SEVERAL, 2);
    let yes = json!({ "choice": "chat" });
    rig.ruvi.take(methods::UI_CONFIRM, &yes).await;
    let page = rig.drawn().await;
    assert_eq!(lines(&page).len(), 1);
    let forgot = rig.calls.lock().unwrap()[1].clone();
    assert_eq!(forgot["params"]["ids"], json!(["n3", "n1"]));
    rig.key(DELETE_SEVERAL, 0);
    let told = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(told["message"], NO_AGENTS);
}
