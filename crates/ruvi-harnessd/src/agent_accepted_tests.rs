//! When accepted code is delivered, and how the agent hears about it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use super::*;

/// Notes what it gets, and fails while `broken`.
#[derive(Clone, Debug, Default)]
struct Notes {
    got: Arc<Mutex<Vec<Vec<AcceptedFile>>>>,
    broken: Arc<AtomicBool>,
}

impl Deliver for Notes {
    fn deliver(&self, files: &[AcceptedFile]) -> Delivered {
        self.got.lock().unwrap().push(files.to_vec());
        if self.broken.load(Ordering::Relaxed) {
            // The first file got there.
            return Delivered {
                news: "one\n".to_owned(),
                done: 1,
                problem: Some("busy".to_owned()),
            };
        }
        Delivered {
            news: format!("{} files\n", files.len()),
            done: files.len(),
            problem: None,
        }
    }
}

fn file(path: &str, before: &str, after: &str) -> AcceptedFile {
    let text = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    AcceptedFile {
        path: path.to_owned(),
        before: text(before),
        after: text(after),
    }
}

fn accepted() -> (Notes, Arc<AcceptedCode>) {
    let notes = Notes::default();
    let code = AcceptedCode::new(Box::new(notes.clone()));
    (notes, Arc::new(code))
}

/// Answers every message; a `slow` call waits until the test lets it go.
struct Tools {
    started: Mutex<Sender<()>>,
    go: Mutex<Receiver<()>>,
}

impl AgentToolService for Tools {
    fn handle(&self, _caller: &McpCaller, message: &Value) -> Option<Value> {
        match message["params"]["name"].as_str() {
            Some("slow") => {
                self.started.lock().unwrap().send(()).unwrap();
                self.go.lock().unwrap().recv().unwrap();
            }
            Some("refused") => return Some(json!({ "error": { "code": -1 } })),
            _ => {}
        }
        let text = json!({ "type": "text", "text": "answer" });
        Some(json!({ "result": { "content": [text] } }))
    }
}

/// The tools, and the ends to follow and to end a slow call.
fn tools(accepted: &Arc<AcceptedCode>) -> (Arc<WithAcceptedCode>, Receiver<()>, Sender<()>) {
    let (started, wait) = channel();
    let (end, go) = channel();
    let tools = Tools {
        started: Mutex::new(started),
        go: Mutex::new(go),
    };
    let tools = WithAcceptedCode::new(Arc::new(tools), Arc::clone(accepted));
    (Arc::new(tools), wait, end)
}

fn call(tools: &WithAcceptedCode, name: &str) -> Value {
    let message = json!({ "id": 1, "method": "tools/call", "params": { "name": name } });
    tools.handle(&McpCaller::new("b-1"), &message).unwrap()
}

/// It arrives before the next tool runs, and its answer says so, once. A
/// refused call can't say it, so the one after does.
#[test]
fn the_next_tool_call_delivers_it() {
    let (notes, code) = accepted();
    let (tools, ..) = tools(&code);
    code.add(&[file("a.rs", "old", "new")]);
    let list = json!({ "id": 1, "method": "tools/list" });
    tools.handle(&McpCaller::new("b-1"), &list);
    assert_eq!(notes.got.lock().unwrap().len(), 0);

    assert!(call(&tools, "refused")["error"].is_object());
    assert_eq!(*notes.got.lock().unwrap(), [[file("a.rs", "old", "new")]]);
    let answer = call(&tools, "read");
    let content = answer["result"]["content"].as_array().unwrap();
    assert_eq!(content[0]["text"], "answer");
    assert_eq!(content[1]["text"], "1 files\n");
    let answer = call(&tools, "read");
    assert_eq!(answer["result"]["content"].as_array().unwrap().len(), 1);
}

#[test]
fn a_turn_starts_with_it() {
    let (_, code) = accepted();
    assert_eq!(code.before_turn(), None);
    code.add(&[file("a.rs", "old", "new"), file("b.rs", "", "new")]);
    assert_eq!(code.before_turn().as_deref(), Some("2 files\n"));
    assert_eq!(code.before_turn(), None);
}

/// No file changes under a tool that runs.
#[test]
fn it_waits_while_a_tool_runs() {
    let (notes, code) = accepted();
    let (tools, started, end) = tools(&code);
    let slow = {
        let tools = Arc::clone(&tools);
        thread::spawn(move || call(&tools, "slow"))
    };
    started.recv().unwrap();
    code.add(&[file("a.rs", "old", "new")]);
    call(&tools, "read");
    assert_eq!(notes.got.lock().unwrap().len(), 0);
    end.send(()).unwrap();
    slow.join().unwrap();
    call(&tools, "read");
    assert_eq!(notes.got.lock().unwrap().len(), 1);
}

/// Changes in a row are one, and one the user took back in time is none.
#[test]
fn changes_of_one_file_are_put_together() {
    let (notes, code) = accepted();
    code.add(&[file("a.rs", "1", "2"), file("b.rs", "1", "2")]);
    code.add(&[file("a.rs", "2", "3"), file("b.rs", "2", "1")]);
    // The user typed in between.
    code.add(&[file("a.rs", "3 typed", "4")]);
    code.before_turn();
    let wanted = [file("a.rs", "1", "3"), file("a.rs", "3 typed", "4")];
    assert_eq!(*notes.got.lock().unwrap(), [wanted]);
}

/// What failed is tried again, without what got there, a few times a turn.
#[test]
fn a_failed_delivery_is_tried_again() {
    let (notes, code) = accepted();
    let (tools, ..) = tools(&code);
    notes.broken.store(true, Ordering::Relaxed);
    let files: Vec<_> = ["a", "b", "c", "d", "e"].map(|p| file(p, "1", "2")).into();
    code.add(&files);
    assert_eq!(code.before_turn().as_deref(), Some("one\n"));
    for _ in 0..5 {
        call(&tools, "read");
    }
    assert_eq!(notes.got.lock().unwrap().len(), MAX_TRIES);
    notes.broken.store(false, Ordering::Relaxed);
    assert_eq!(code.before_turn().as_deref(), Some("2 files\n"));
}
