//! A turn goes on without the Ruvi that sent it, and the next one gets all
//! of it.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};

use crate::agent_output::TURN_OUTPUT_LIMIT_BYTES;
use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::backend::{
    AgentBackend, AgentEvent, BackendCapabilities, BackendError, CancelHandle, PromptRequest,
    SessionHandle, SessionOpenRequest, TurnHooks, TurnReport,
};
use crate::chats::turns::MAX_KEPT_TURNS;
use crate::config::HarnessConfig;
use crate::peer::{
    AGENT_ANSWERED, AGENT_ASKED, AGENT_CONFIRM, AGENT_OUTPUT, PeerAsk, TURN_ENDED, TURN_STARTED,
    TURNS_KEPT,
};
use crate::supervisor::Supervisor;
use crate::test_agent::{Fixture, ID, fixture, fixture_with_config};

/// Long enough for another thread on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(10);
/// Long enough to see that nothing comes.
const QUIET: Duration = Duration::from_millis(100);

/// What the agent does next in its turn.
enum Do {
    Say(String),
    Ask(Sender<PermissionDecision>),
    End,
}

/// An agent that does what the test says.
struct Scripted(Receiver<Do>);

impl AgentBackend for Scripted {
    fn provider_id(&self) -> &'static str {
        "scripted"
    }

    fn initialize(&mut self) -> Result<BackendCapabilities, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn open_session(&mut self, _: &SessionOpenRequest) -> Result<SessionHandle, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn cancel_handle(&mut self, _: &str) -> Result<CancelHandle, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        Ok(())
    }

    fn send_prompt_hooked(
        &mut self,
        _: &PromptRequest,
        hooks: &mut dyn TurnHooks,
    ) -> Result<TurnReport, BackendError> {
        loop {
            match self.0.recv().map_err(|_| BackendError::TransportClosed)? {
                Do::Say(text) => hooks.event(&AgentEvent::TextDelta { text }),
                Do::Ask(answer) => {
                    let asked = hooks.permission(&PermissionRequest {
                        tool: "shell".to_owned(),
                        summary: "ls".to_owned(),
                        input: Value::Null,
                    });
                    answer.send(asked).unwrap();
                }
                Do::End => {
                    return Ok(TurnReport {
                        stop_reason: Some("end_turn".to_owned()),
                        ..TurnReport::default()
                    });
                }
            }
        }
    }
}

/// A Ruvi: what it was told, and its answers to questions. Without one it is
/// gone.
struct Client {
    told: Sender<(String, Value)>,
    answers: Option<Receiver<Value>>,
}

impl PeerAsk for Client {
    fn ask(&mut self, method: &str, params: &Value, timeout: Duration) -> Option<Value> {
        let answers = self.answers.as_ref()?;
        self.told.send((method.to_owned(), params.clone())).ok()?;
        answers.recv_timeout(timeout).ok()
    }

    fn notify(&mut self, method: &str, params: &Value) {
        let _ = self.told.send((method.to_owned(), params.clone()));
    }
}

/// A request of a Ruvi that runs.
struct Asked {
    told: Receiver<(String, Value)>,
    answers: Sender<Value>,
    result: JoinHandle<Value>,
}

impl Asked {
    /// The next thing it was told.
    fn next(&self, method: &str) -> Value {
        let (told, params) = self.told.recv_timeout(PATIENCE).unwrap();
        assert_eq!(told, method, "{params}");
        params
    }

    fn output(&self) -> String {
        self.next(AGENT_OUTPUT)["text"].as_str().unwrap().to_owned()
    }

    fn started(&self) -> String {
        self.next(TURN_STARTED)["key"].as_str().unwrap().to_owned()
    }

    fn is_quiet(&self) -> bool {
        self.told.recv_timeout(QUIET).is_err()
    }
}

fn ask(fx: &Fixture, method: &'static str, more: &Value, gone: bool) -> Asked {
    let (tell, told) = channel();
    let (answers, answered) = channel();
    let mut client = Client {
        told: tell,
        answers: (!gone).then_some(answered),
    };
    let mut params = json!({ "repoPath": fx.repo, "id": ID });
    for (name, value) in more.as_object().into_iter().flatten() {
        params[name] = value.clone();
    }
    let sup = fx.sup.clone();
    let result = std::thread::spawn(move || {
        let ask = json!({ "id": 1, "method": method, "params": params });
        sup.handle_request_with(&ask, Some(&mut client)).unwrap()
    });
    Asked {
        told,
        answers,
        result,
    }
}

const SENT: fn() -> Value = || json!({ "prompt": "go", "confirm": true, "keep": true });

/// A message from a Ruvi that is there.
fn prompt(fx: &Fixture) -> Asked {
    ask(fx, "agent/prompt", &SENT(), false)
}

/// Opens the chat: what the daemon keeps of it, from the start.
fn watch(fx: &Fixture) -> (Asked, Value) {
    let asked = ask(fx, "turn/watch", &Value::Null, false);
    let kept = asked.next(TURNS_KEPT);
    (asked, kept["turns"].clone())
}

fn agent(fx: &Fixture) -> Sender<Do> {
    let (script, does) = channel();
    fx.attach_working_agent(Box::new(Scripted(does)));
    script
}

fn say(script: &Sender<Do>, text: &str) {
    script.send(Do::Say(text.to_owned())).unwrap();
}

fn asks(script: &Sender<Do>) -> Receiver<PermissionDecision> {
    let (tell, decided) = channel();
    script.send(Do::Ask(tell)).unwrap();
    decided
}

fn end(script: &Sender<Do>, asked: Asked) -> Value {
    script.send(Do::End).unwrap();
    asked.result.join().unwrap()
}

/// The daemon ends, and starts again on the same data.
fn restart(fx: &mut Fixture) {
    if fx.sup.agents.get(&fx.repo, ID).is_some() {
        fx.call("agent/stop", &Value::Null).unwrap();
    }
    fx.sup = Supervisor::with_config(fx.tmp.path().join("data"), fx.sup.config().clone());
}

fn turn_files(fx: &Fixture) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut dirs = vec![fx.tmp.path().join("data/chats")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            if entry.path().is_dir() {
                dirs.push(entry.path());
            } else if entry.path().parent().unwrap().ends_with("turns") {
                found.push(entry.path());
            }
        }
    }
    found
}

#[test]
fn a_turn_that_ended_without_a_ruvi_is_told_whole_until_it_was_saved() {
    let mut fx = fixture();
    let script = agent(&fx);
    let sent = ask(&fx, "agent/prompt", &SENT(), true);
    let key = sent.started();
    say(&script, "one ");
    say(&script, "two");
    end(&script, sent);

    // Also by the next daemon, and as often as it is asked for.
    for _ in 0..2 {
        let (watched, kept) = watch(&fx);
        assert_eq!(kept, json!([key]));
        assert_eq!(watched.started(), key);
        assert_eq!(watched.output(), "one two");
        let ended = watched.next(TURN_ENDED);
        assert_eq!(ended["key"], *key);
        assert_eq!(ended["result"]["report"]["stop_reason"], "end_turn");
        assert_eq!(watched.result.join().unwrap()["result"], json!({}));
    }
    restart(&mut fx);
    let (watched, kept) = watch(&fx);
    assert_eq!(kept, json!([key]));
    watched.started();
    assert_eq!(watched.output(), "one two");
    watched.next(TURN_ENDED);

    let modes: Vec<u32> = turn_files(&fx)
        .iter()
        .map(|file| fs::metadata(file).unwrap().permissions().mode() & 0o777)
        .collect();
    assert_eq!(modes, [0o600]);
    fx.call("turn/saved", &json!({ "key": key })).unwrap();
    assert_eq!(watch(&fx).1, json!([]));
    assert_eq!(turn_files(&fx).len(), 0);
}

/// What came before the watcher, while it connects and after it is one text,
/// for the Ruvi that sent the message too.
#[test]
fn a_ruvi_that_opens_during_the_turn_misses_nothing_and_gets_nothing_twice() {
    const WORDS: usize = 2000;
    let fx = fixture();
    let script = agent(&fx);
    let sent = prompt(&fx);
    sent.started();
    let talking = std::thread::spawn(move || {
        for word in 0..WORDS {
            say(&script, &format!("{word} "));
        }
        script.send(Do::End).unwrap();
        script
    });
    let watchers: Vec<Asked> = (0..3).map(|_| watch(&fx).0).collect();
    let whole: String = (0..WORDS).map(|word| format!("{word} ")).collect();
    let _script = talking.join().unwrap();
    for asked in watchers.into_iter().chain([sent]) {
        asked.result.join().unwrap();
        let told = asked.told.iter();
        let output = told.filter(|(method, _)| method == AGENT_OUTPUT);
        let text: String = output
            .map(|(_, p)| p["text"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(text, whole);
    }
}

#[test]
fn a_question_goes_to_the_ruvi_opened_last_and_the_others_see_it() {
    let fx = fixture();
    let script = agent(&fx);
    let sent = prompt(&fx);
    sent.started();
    say(&script, "before");
    let (watched, _) = watch(&fx);
    watched.started();
    assert_eq!(watched.output(), "before");

    let decided = asks(&script);
    let question = watched.next(AGENT_CONFIRM);
    let seen = sent.next(AGENT_OUTPUT);
    assert_eq!(seen["text"], "before");
    let seen = sent.next(AGENT_ASKED);
    assert_eq!(
        (&seen["ask"], &seen["method"]),
        (&question["ask"], &json!(AGENT_CONFIRM))
    );
    assert_eq!(seen["params"]["tool"], "shell");
    // An answer of the one that was not asked counts for nothing.
    sent.answers.send(json!({ "allow": false })).unwrap();
    watched
        .answers
        .send(json!({ "allow": true, "said": "allowed once" }))
        .unwrap();
    assert_eq!(
        decided.recv_timeout(PATIENCE),
        Ok(PermissionDecision::Allow)
    );
    let answered = sent.next(AGENT_ANSWERED);
    assert_eq!(answered["ask"], question["ask"]);
    assert_eq!(answered["answer"]["said"], "allowed once");
    end(&script, sent);
}

/// The one that was opened last closed: the one that sent the message is
/// still there.
#[test]
fn a_question_falls_back_to_the_ruvi_that_sent_the_message() {
    let fx = fixture();
    let script = agent(&fx);
    let sent = prompt(&fx);
    sent.started();
    let gone = ask(&fx, "turn/watch", &Value::Null, true);
    gone.next(TURNS_KEPT);
    gone.started();

    let decided = asks(&script);
    let seen = sent.next(AGENT_ASKED);
    let question = sent.next(AGENT_CONFIRM);
    assert_eq!(question["ask"], seen["ask"]);
    sent.answers.send(json!({ "allow": true })).unwrap();
    assert_eq!(
        decided.recv_timeout(PATIENCE),
        Ok(PermissionDecision::Allow)
    );
    end(&script, sent);
}

/// A question nobody was there for is a no. Later it is only shown.
#[test]
fn a_question_of_the_past_cannot_be_answered() {
    let fx = fixture();
    let script = agent(&fx);
    let sent = ask(&fx, "agent/prompt", &SENT(), true);
    let decided = asks(&script);
    assert_eq!(decided.recv_timeout(PATIENCE), Ok(PermissionDecision::Deny));
    let (watched, _) = watch(&fx);
    watched.started();
    watched.answers.send(json!({ "allow": true })).unwrap();
    watched.next(AGENT_ASKED);
    assert_eq!(watched.next(AGENT_ANSWERED)["answer"], Value::Null);
    assert!(watched.is_quiet());
    end(&script, sent);
}

#[test]
fn a_very_long_turn_is_kept_up_to_its_limit_and_says_so() {
    let fx = fixture();
    let script = agent(&fx);
    let sent = ask(&fx, "agent/prompt", &SENT(), true);
    for _ in 0..3 {
        say(&script, &"x".repeat(TURN_OUTPUT_LIMIT_BYTES / 2));
    }
    end(&script, sent);
    let (watched, _) = watch(&fx);
    watched.result.join().unwrap();
    let told: Vec<Value> = watched
        .told
        .iter()
        .filter(|(method, _)| method == AGENT_OUTPUT)
        .map(|(_, params)| params)
        .collect();
    let size = |kind: &str| -> usize {
        let of_kind = told.iter().filter(|p| p["kind"] == kind);
        of_kind.map(|p| p["text"].as_str().unwrap().len()).sum()
    };
    assert_eq!(size("text"), TURN_OUTPUT_LIMIT_BYTES);
    assert_eq!(told.last().unwrap()["kind"], "status");
    assert!(size("status") > 0);
}

#[test]
fn without_saved_chats_nothing_is_written() {
    let config = HarnessConfig {
        saved_chats_days: 0,
        ..HarnessConfig::default()
    };
    let mut fx = fixture_with_config(config);
    let script = agent(&fx);
    let sent = ask(&fx, "agent/prompt", &SENT(), true);
    let key = sent.started();
    say(&script, "secret");
    end(&script, sent);
    assert_eq!(turn_files(&fx).len(), 0);
    // The daemon still knows it, until it ends.
    assert_eq!(watch(&fx).1, json!([key]));
    restart(&mut fx);
    assert_eq!(watch(&fx).1, json!([]));
}

/// A plugin that never says that it saved a turn doesn't fill the disk.
#[test]
fn only_the_newest_turns_are_kept_and_the_loss_is_told() {
    let mut fx = fixture();
    let script = agent(&fx);
    let mut keys = Vec::new();
    for _ in 0..MAX_KEPT_TURNS + 2 {
        let sent = ask(&fx, "agent/prompt", &SENT(), true);
        keys.push(sent.started());
        end(&script, sent);
    }
    restart(&mut fx);
    let (watched, kept) = watch(&fx);
    assert_eq!(kept, json!(keys[2..]));
    assert_eq!(turn_files(&fx).len(), MAX_KEPT_TURNS);
    let started: Vec<Value> = {
        watched.result.join().unwrap();
        let told = watched.told.iter();
        told.filter(|(method, _)| method == TURN_STARTED)
            .map(|(_, p)| p)
            .collect()
    };
    let lost: u64 = started.iter().filter_map(|p| p["lost"].as_u64()).sum();
    assert_eq!(lost, 2);
}

#[test]
fn a_deleted_chat_takes_its_turns_along() {
    let fx = fixture();
    let script = agent(&fx);
    let sent = ask(&fx, "agent/prompt", &SENT(), true);
    sent.started();
    end(&script, sent);
    assert_eq!(turn_files(&fx).len(), 1);
    fx.call("chat/delete", &json!({ "stopIfRunning": true }))
        .unwrap();
    assert_eq!(turn_files(&fx).len(), 0);
    assert_eq!(watch(&fx).1, json!([]));
}

/// Its end must not bring the chat back.
#[test]
fn a_chat_deleted_during_its_turn_stays_deleted() {
    let fx = fixture();
    let script = agent(&fx);
    let sent = prompt(&fx);
    sent.started();
    let (watched, _) = watch(&fx);
    watched.started();
    let slot = fx.sup.agents.get(&fx.repo, ID).unwrap();
    let hold = slot.resources.lock().unwrap().take();
    drop(hold);
    fx.call("chat/delete", &Value::Null).unwrap();
    end(&script, sent);
    // The one that watches still hears how it ended.
    watched.next(TURN_ENDED);
    assert_eq!(turn_files(&fx).len(), 0);
    assert!(fx.call("chat/read", &Value::Null).is_err());
}

/// The command line and an older plugin show the answer themselves and never
/// say that they saved it.
#[test]
fn a_turn_nobody_asked_to_keep_is_not_kept() {
    let fx = fixture();
    let script = agent(&fx);
    let sent = ask(&fx, "agent/prompt", &json!({ "prompt": "go" }), false);
    say(&script, "hi");
    assert_eq!(sent.output(), "hi");
    end(&script, sent);
    assert_eq!(watch(&fx).1, json!([]));
}

/// A name from a client is never a path.
#[test]
fn a_saved_turn_is_one_of_the_chat() {
    let fx = fixture();
    let bad = fx.call("turn/saved", &json!({ "key": "../../chat" }));
    assert_eq!(bad, Ok(json!({})));
    assert!(fx.call("chat/read", &Value::Null).is_ok());
}

/// Two turns of one agent, each with its own end.
#[test]
fn a_message_that_waits_for_the_turn_before_it_is_kept_too() {
    let fx = fixture();
    let script = Arc::new(Mutex::new(agent(&fx)));
    let first = ask(&fx, "agent/prompt", &SENT(), true);
    first.started();
    let second = ask(&fx, "agent/prompt", &SENT(), true);
    second.started();
    let script = script.lock().unwrap();
    let (watched, kept) = watch(&fx);
    assert_eq!(kept.as_array().unwrap().len(), 2);
    watched.started();
    say(&script, "a");
    assert_eq!(watched.output(), "a");
    script.send(Do::End).unwrap();
    watched.next(TURN_ENDED);
    watched.started();
    say(&script, "b");
    assert_eq!(watched.output(), "b");
    script.send(Do::End).unwrap();
    watched.next(TURN_ENDED);
    for sent in [first, second] {
        sent.result.join().unwrap();
    }
}
