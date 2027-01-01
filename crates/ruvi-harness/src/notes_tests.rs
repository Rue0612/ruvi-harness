use std::path::Path;
use std::time::Duration;

use ruvi_harnessd::project_chat::PROJECT_CHAT;
use ruvi_plugin_sdk::protocol::methods;

use super::*;
use crate::notes_text::headings;
use crate::test_daemon::{Ruvi, fake, fake_calls, fake_calls_in_turn};

/// What a daemon in `dir` is asked, once it says that `notes` wait and
/// `answered` to the user's answer.
fn daemon(dir: &Path, notes: &Value, answered: &Value) -> Arc<Mutex<Vec<Value>>> {
    let waiting = json!({ "notes": notes });
    let answers = [
        ("memory/waiting", waiting),
        ("memory/answer", answered.clone()),
    ];
    fake_calls(dir, &answers)
}

fn two() -> Value {
    json!([
        { "id": "n1", "title": "The picker", "text": "Look here.", "at": ["a.rs open"] },
        { "id": "n2", "title": "Tests", "text": "Run alone.", "at": ["c.rs"] },
    ])
}

fn target(dir: &Path, id: &str) -> Target {
    Target {
        id: id.to_owned(),
        project_root: dir.join("project"),
        socket: dir.join("daemon.sock").into(),
    }
}

fn notes_in(dir: &Path) -> Notes {
    let notes = Notes::default();
    notes.files.keep_in(dir);
    notes
}

/// The text of the next block that Ruvi is asked to show or change.
async fn next_text(ruvi: &mut Ruvi) -> String {
    loop {
        let (_, params) = ruvi.next(&json!({})).await;
        for text in [&params["text"], &params["blocks"][0]["text"]] {
            if let Some(text) = text.as_str() {
                return text.to_owned();
            }
        }
    }
}

/// Opens the notes and returns the parameters of their review, number 7.
async fn opened(ruvi: &mut Ruvi, notes: &Notes, target: &Target) -> Value {
    let (host, notes, target) = (ruvi.host.clone(), notes.clone(), target.clone());
    let opening = tokio::spawn(async move { notes.open(&host, &target).await });
    let params = loop {
        let (method, params) = ruvi.next(&json!({ "review": 7 })).await;
        if method == methods::REVIEW_PROPOSE {
            break params;
        }
    };
    // The chat tells Ruvi on its own that something waits, at any moment.
    let (method, focus) = loop {
        let call = ruvi.next(&json!({})).await;
        if call.0 != methods::CHAT_PENDING {
            break call;
        }
    };
    assert_eq!(
        (method.as_str(), &focus["review"]),
        (methods::REVIEW_FOCUS, &json!(7))
    );
    opening.await.unwrap().unwrap();
    params
}

fn file_of(params: &Value) -> PathBuf {
    params["changes"][0]["path"].as_str().unwrap().into()
}

async fn answer_to(calls: &Mutex<Vec<Value>>) -> Value {
    for _ in 0..200 {
        let answer = {
            let calls = calls.lock().unwrap();
            let mut calls = calls.iter();
            calls
                .find(|call| call["method"] == "memory/answer")
                .cloned()
        };
        if let Some(answer) = answer {
            return answer["params"].clone();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no answer arrived");
}

#[tokio::test]
async fn a_line_opens_the_notes_and_the_answer_goes_to_the_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let refused = json!([{ "id": "n2", "why": "c.rs is not there" }]);
    let answered = json!({ "kept": ["n1"], "refused": refused, "leftOut": 0 });
    let calls = daemon(dir.path(), &two(), &answered);
    let (mut ruvi, notes) = (Ruvi::new(), notes_in(dir.path()));
    let target = target(dir.path(), "claude-1");
    let feed = Feed::new(ruvi.host.clone(), 1, crate::news::News::default());

    notes.look(&target, &feed).await;
    assert_eq!(next_text(&mut ruvi).await, "2 notes to look at");
    assert_eq!(notes.needs(), [(agent_of(&target), LOOK.to_owned())]);

    let params = opened(&mut ruvi, &notes, &target).await;
    assert_eq!(params["list"], "note");
    let file = file_of(&params);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), headings(2));
    let edit = &params["changes"][0]["edits"][0];
    assert_eq!(edit["end"], json!({ "line": 2, "col": 0 }));
    let text = edit["text"].as_str().unwrap();
    assert!(text.starts_with("Note 1 of 2\nThe picker\n\nLook here.\nat a.rs open\n"));

    // The user changes the second note and keeps both.
    std::fs::write(&file, text.replace("Run alone.", "Run them alone.")).unwrap();
    assert!(!notes.resolved(&json!({ "review": 8 })));
    assert!(notes.resolved(&json!({ "review": 7, "applied": [] })));
    let answer = answer_to(&calls).await;
    assert_eq!(answer["id"], "claude-1");
    assert_eq!(answer["answer"]["keep"][0], two()[0]);
    assert_eq!(answer["answer"]["keep"][1]["text"], "Run them alone.");
    assert_eq!(answer["answer"]["leave"], json!([]));

    let told = next_text(&mut ruvi).await;
    let lines = "✓ 1 note kept for the next agents\nThe picker\nNot kept: Tests: c.rs is not there";
    assert_eq!(told, lines);
    assert!(!file.exists(), "the notes are in the memory only");
    // The daemon of this test still has both: they get a new line, and open
    // with what the user wrote.
    assert_eq!(next_text(&mut ruvi).await, "2 notes to look at");
    let params = opened(&mut ruvi, &notes, &target).await;
    let text = params["changes"][0]["edits"][0]["text"].as_str().unwrap();
    assert!(text.contains("Run them alone.") && text.contains("Look here."));
}

#[tokio::test]
async fn a_note_left_out_is_named_and_one_with_no_answer_waits() {
    let dir = tempfile::tempdir().unwrap();
    let answered = json!({ "kept": [], "refused": [], "leftOut": 1 });
    let calls = daemon(dir.path(), &two(), &answered);
    let (mut ruvi, notes) = (Ruvi::new(), notes_in(dir.path()));
    let target = target(dir.path(), "claude-1");
    notes
        .look(
            &target,
            &Feed::new(ruvi.host.clone(), 1, crate::news::News::default()),
        )
        .await;

    // Closed with no answer: nothing is sent, and it opens again.
    let file = file_of(&opened(&mut ruvi, &notes, &target).await);
    assert!(notes.resolved(&json!({ "review": 7, "applied": [] })));
    while file.exists() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    opened(&mut ruvi, &notes, &target).await;
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .all(|call| call["method"] != "memory/answer")
    );

    let left = json!([{ "rejectionReasons": [{ "baseLine": 3, "reason": "" }] }]);
    assert!(notes.resolved(&json!({ "review": 7, "applied": left })));
    let answer = answer_to(&calls).await;
    assert_eq!(answer["answer"], json!({ "keep": [], "leave": ["n2"] }));
}

#[tokio::test]
async fn nothing_is_said_when_no_note_waits_or_the_daemon_is_old() {
    let dir = tempfile::tempdir().unwrap();
    let (ruvi, notes) = (Ruvi::new(), notes_in(dir.path()));
    fake(dir.path(), &[]);
    let target = target(dir.path(), "claude-1");
    let feed = Feed::new(ruvi.host.clone(), 1, crate::news::News::default());
    notes.look(&target, &feed).await;
    assert_eq!(notes.needs(), []);
    assert!(notes.open(&ruvi.host, &target).await.is_err());
}

/// That chat never ends, so its line comes to the end again when there are
/// more notes, and no earlier one waits beside it.
#[tokio::test]
async fn in_the_projects_chat_one_line_waits_after_the_newest_notes() {
    let dir = tempfile::tempdir().unwrap();
    let first = json!({ "notes": [two()[0]] });
    let both = json!({ "notes": two() });
    let waiting = [&first, &first, &both].map(|notes| ("memory/waiting", notes.clone()));
    fake_calls_in_turn(dir.path(), &waiting);
    let (mut ruvi, notes) = (Ruvi::new(), notes_in(dir.path()));
    let target = target(dir.path(), PROJECT_CHAT);
    let feed = Feed::new(ruvi.host.clone(), 1, crate::news::News::default());
    notes.look(&target, &feed).await;
    let line = ruvi.take(methods::CHAT_APPEND, &json!({})).await;
    assert_eq!(line["blocks"][0]["text"], "1 note to look at");
    ruvi.take(methods::CHAT_PENDING, &json!({})).await;
    notes.look(&target, &feed).await;
    notes.look(&target, &feed).await;
    let old = line["blocks"][0]["id"].clone();
    let line = ruvi.take(methods::CHAT_APPEND, &json!({})).await;
    assert_eq!(line["blocks"][0]["text"], "2 notes to look at");
    ruvi.take(methods::CHAT_PENDING, &json!({})).await;
    let update = ruvi.take(methods::CHAT_UPDATE, &json!({})).await;
    assert_eq!(
        (&update["block"], &update["text"]),
        (&old, &json!(FURTHER_DOWN))
    );
    let waits = ruvi.take(methods::CHAT_PENDING, &json!({})).await;
    assert_eq!(waits["blocks"], json!([line["blocks"][0]["id"]]));
    assert_eq!(notes.needs().len(), 1);

    let params = opened(&mut ruvi, &notes, &target).await;
    assert_eq!(params["title"], "Notes Project chat");
}
