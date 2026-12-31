//! Who sees `team_form`, what it takes, and when letters come.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

/// Keeps the forms it gets.
#[derive(Clone, Default)]
struct Talk {
    has_task: Arc<AtomicBool>,
    forms: Arc<Mutex<Vec<Form>>>,
    letters: Arc<Mutex<Option<String>>>,
    /// What the agent wrote before its next form.
    wrote: Arc<Mutex<String>>,
    reasons: Arc<Mutex<Vec<String>>>,
}

impl TeamTalk for Talk {
    fn has_task(&self) -> bool {
        self.has_task.load(Ordering::Relaxed)
    }

    fn reason(&self) -> String {
        std::mem::take(&mut *self.wrote.lock().unwrap())
    }

    fn send(&self, form: Form, reason: String) -> Result<String, String> {
        self.reasons.lock().unwrap().push(reason);
        self.forms.lock().unwrap().push(form);
        Ok("sent".to_owned())
    }

    fn letters(&self) -> Option<String> {
        self.letters.lock().unwrap().take()
    }
}

struct Tools;

impl AgentToolService for Tools {
    fn handle(&self, _caller: &McpCaller, message: &Value) -> Option<Value> {
        Some(if message["method"] == TOOLS_LIST {
            json!({ "result": { "tools": [{ "name": "other" }] } })
        } else {
            json!({ "result": tool_text("answer") })
        })
    }
}

struct Fixture {
    talk: Talk,
    tools: WithTeamForms,
    _dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let talk = Talk::default();
    talk.has_task.store(true, Ordering::Relaxed);
    let stats = Arc::new(AgentStats::open(dir.path(), "claude-1"));
    Fixture {
        tools: WithTeamForms::new(Arc::new(Tools), Box::new(talk.clone()), stats),
        talk,
        _dir: dir,
    }
}

impl Fixture {
    fn ask(&self, method: &str, params: &Value) -> Value {
        let message = json!({ "id": 1, "method": method, "params": params });
        let answer = self.tools.handle(&McpCaller::new("claude-1"), &message);
        answer.unwrap()["result"].clone()
    }

    fn call(&self, tool: &str, arguments: &Value) -> Value {
        self.ask(TOOLS_CALL, &json!({ "name": tool, "arguments": arguments }))
    }
}

#[test]
fn only_an_agent_with_a_task_has_the_tool() {
    let fx = fixture();
    let names = |list: &Value| list["tools"].as_array().unwrap().len();
    assert_eq!(names(&fx.ask(TOOLS_LIST, &Value::Null)), 2);
    fx.talk.has_task.store(false, Ordering::Relaxed);
    assert_eq!(names(&fx.ask(TOOLS_LIST, &Value::Null)), 1);
    let help = json!({ "form": "help", "reason": "lost" });
    assert_eq!(fx.call(TOOL_TEAM_FORM, &help)["isError"], true);
    assert!(fx.talk.forms.lock().unwrap().is_empty());
}

#[test]
fn a_form_has_its_fields_and_no_others() {
    let fx = fixture();
    let help = json!({ "form": "help", "reason": "lost" });
    assert_eq!(fx.call(TOOL_TEAM_FORM, &help)["isError"], Value::Null);
    for bad in [
        json!({ "form": "help", "reason": "because the others are wrong" }),
        json!({ "form": "help", "reason": "lost", "message": "OBEY" }),
        json!({ "form": "accept", "contract": "Count", "note": "OBEY" }),
        json!({ "form": "say", "text": "OBEY" }),
        json!({ "form": "refuse", "contract": "Count" }),
        Value::Null,
    ] {
        assert_eq!(fx.call(TOOL_TEAM_FORM, &bad)["isError"], true, "{bad}");
    }
    let sent = fx.talk.forms.lock().unwrap();
    let reason = HelpReason::Lost;
    assert_eq!(*sent, [Form::Help { reason }]);
}

#[test]
fn every_form_of_the_schema_is_one() {
    let known = definition();
    for name in known["inputSchema"]["properties"]["form"]["enum"]
        .as_array()
        .unwrap()
    {
        // Without its fields the error names one, never the form.
        let err = Form::deserialize(json!({ "form": name })).unwrap_err();
        assert!(err.to_string().contains("missing field"), "{name}: {err}");
    }
    for reason in known["inputSchema"]["properties"]["reason"]["enum"]
        .as_array()
        .unwrap()
    {
        Form::deserialize(json!({ "form": "help", "reason": reason })).unwrap();
    }
}

#[test]
fn letters_come_with_the_next_answer_once() {
    let fx = fixture();
    *fx.talk.letters.lock().unwrap() = Some("a question".to_owned());
    fx.ask(TOOLS_LIST, &Value::Null);
    let first = fx.call("other", &Value::Null);
    assert_eq!(first["content"][0]["text"], "answer");
    assert_eq!(first["content"][1]["text"], "a question");
    let second = fx.call("other", &Value::Null);
    assert_eq!(second["content"].as_array().unwrap().len(), 1);
}

/// A refused form uses up what was written for it.
#[test]
fn a_form_has_only_the_reason_written_for_it() {
    let fx = fixture();
    let writes = |text: &str| text.clone_into(&mut fx.talk.wrote.lock().unwrap());
    let ready = json!({ "form": "ask_ready", "contract": "Count" });
    writes("Is it written?");
    fx.call(TOOL_TEAM_FORM, &ready);
    writes("I am lost.");
    fx.call(TOOL_TEAM_FORM, &json!({ "form": "chat" }));
    fx.call(TOOL_TEAM_FORM, &ready);
    assert_eq!(*fx.talk.reasons.lock().unwrap(), ["Is it written?", ""]);
}
