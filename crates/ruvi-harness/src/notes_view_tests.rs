//! The window of a project's notes against a fake Ruvi and a fake daemon.

use std::fs;
use std::path::Path;

use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;

use super::*;
use crate::test_daemon::{Ruvi, serve};

const VIEW: u64 = 5;
const REVIEW: u64 = 7;

fn note(id: &str, title: &str, agent: Option<&str>) -> Value {
    json!({
        "id": id, "title": title, "text": format!("Text of {id}."), "at": ["src/a.rs open"],
        "agent": agent, "atMs": now() * 1000, "quarantined": false,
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

    fn last_call(&self) -> Value {
        self.calls.lock().unwrap().last().unwrap().clone()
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
    assert_eq!(details[0]["lines"][0][0]["text"], "The picker");
    assert_eq!(details[0]["lines"][1][0]["text"], "Text of n3.");
    assert_eq!(details[0]["lines"][2][0]["text"], "at src/a.rs open");
    assert_eq!(details[2]["lines"][0][0]["text"], "A bad one");
    assert_eq!(details[2]["lines"][1][0]["text"], WHY);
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
    assert_eq!(asked["defaultId"], KEEP);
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

/// The user finished without a yes: nothing goes to the daemon.
#[tokio::test]
async fn a_change_left_out_changes_nothing() {
    let mut rig = Rig::new(&[("memory/notes", three())]);
    rig.open().await;
    let (file, _) = rig.edit().await;
    rig.finish(&json!([{ "rejectionReasons": [{ "baseLine": 2 }] }]));
    while file.exists() {
        tokio::task::yield_now().await;
    }
    assert_eq!(rig.last_call()["method"], "memory/notes");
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

#[tokio::test]
async fn full_title_appears_in_details_even_when_list_truncates_it() {
    let long = "A very long note title that gets cut in the narrow list column\x07";
    let mut item = note("n9", long, Some("claude-1"));
    item["text"] = json!("Body line.");
    let mut rig = Rig::new(&[("memory/notes", json!({ "notes": [item] }))]);
    rig.open().await;
    let resized = json!({ "view": VIEW, "cols": 40, "rows": 20 });
    rig.view.resized(&rig.ruvi.host, &resized);
    let page = rig.drawn().await;
    let list_title = page["lines"][0][0]["text"].as_str().unwrap();
    assert!(list_title.contains('…'), "{list_title}");
    let detail_title = page["details"][0]["lines"][0][0]["text"].as_str().unwrap();
    assert_eq!(
        detail_title,
        "A very long note title that gets cut in the narrow list column\\u0007"
    );
}

#[tokio::test]
async fn read_opens_scrollable_viewer_for_all_notes_and_closing_keeps_list() {
    let mut empty = note("n4", "Empty\x1b[31m body", None);
    empty["text"] = json!("");
    empty["at"] = json!([]);
    let mut notes = three()["notes"].as_array().unwrap().clone();
    notes.push(empty);
    let mut rig = Rig::new(&[("memory/notes", json!({ "notes": notes }))]);
    let page = rig.open().await;
    let keys = page["keys"].as_array().unwrap();
    assert!(
        keys.iter()
            .any(|k| k["action"] == READ && k["key"] == "<CR>"),
        "{keys:#?}"
    );

    // Filter to verify closing the reader keeps search state intact.
    rig.key(FIND, 0);
    rig.drawn().await;
    let submit = json!({ "view": VIEW, "text": "e" });
    assert!(rig.view.submitted(&rig.ruvi.host, &submit));
    rig.drawn().await;

    let cases = [
        (
            2,
            "The picker",
            "claude-1",
            "Text of n3.",
            "at src/a.rs open",
        ),
        (
            3,
            "A test failed",
            "the harness",
            "Written by the harness",
            "Text of n2.",
        ),
        (4, "A bad one", "not used", WHY, "Text of n1."),
        (
            5,
            "Empty\\\\u001b[31m body",
            "the harness",
            "Written by the harness",
            "",
        ),
    ];
    for (idx, (line, title, meta, status_or_body, extra)) in cases.into_iter().enumerate() {
        let reader_id = 40 + u64::try_from(idx).unwrap();
        rig.key(READ, line);
        let opened = rig
            .ruvi
            .take(methods::UI_OPEN, &json!({ "view": reader_id }))
            .await;
        while rig.view.lock().as_ref().is_some_and(|open| open.busy) {
            tokio::task::yield_now().await;
        }
        assert_eq!(opened["kind"], "float");
        assert_eq!(opened["list"], false);
        assert!(has_text(&opened, title), "{opened}");
        assert!(has_text(&opened, meta), "{opened}");
        assert!(has_text(&opened, status_or_body), "{opened}");
        if !extra.is_empty() {
            assert!(has_text(&opened, extra), "{opened}");
        }
        // Closing the reader closes only the reader and preserves NotesView.
        assert!(rig.view.closed(&json!({ "view": reader_id })));
        let open = rig.view.lock();
        let open = open.as_ref().expect("NotesView stays open");
        assert_eq!(open.reader, None);
        assert_eq!(open.words, "e");
    }

    // Closing the notes view itself drops it.
    assert!(rig.view.closed(&json!({ "view": VIEW })));
    assert!(rig.view.lock().is_none());
}
