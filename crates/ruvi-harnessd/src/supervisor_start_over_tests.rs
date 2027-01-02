use std::fs;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use collective::plan::Plan;
use collective::team::Team;
use serde_json::{Value, json};

use crate::backend::{
    AgentBackend, BackendCapabilities, BackendError, CancelHandle, PromptRequest, SessionHandle,
    SessionOpenRequest, TurnHooks, TurnReport,
};
use crate::chats::{Chat, ChatKey, WhyUnread};
use crate::lifetime::Kind;
use crate::supervisor::{CONVERSATION_LOST, INVALID_PARAMS, REVIEW_ERROR};
use crate::team_goals::{Goal, NewGoal};
use crate::test_agent::{Fixture, ID, fixture};

const NEW_SESSION: &str = "s-2";
/// Longer than a team takes to pause or to go on.
const LONGEST: Duration = Duration::from_secs(20);

/// What the provider was asked.
#[derive(Default)]
struct Seen {
    opened: Vec<SessionOpenRequest>,
    prompted: Vec<PromptRequest>,
}

/// A provider that no longer has its first session.
struct Forgetful(Arc<Mutex<Seen>>);

impl AgentBackend for Forgetful {
    fn provider_id(&self) -> &'static str {
        "forgetful"
    }

    fn initialize(&mut self) -> Result<BackendCapabilities, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn open_session(&mut self, req: &SessionOpenRequest) -> Result<SessionHandle, BackendError> {
        self.0.lock().unwrap().opened.push(req.clone());
        Ok(SessionHandle {
            provider_id: "forgetful".to_owned(),
            session_id: NEW_SESSION.to_owned(),
        })
    }

    fn send_prompt_hooked(
        &mut self,
        req: &PromptRequest,
        _: &mut dyn TurnHooks,
    ) -> Result<TurnReport, BackendError> {
        self.0.lock().unwrap().prompted.push(req.clone());
        if req.session_id == NEW_SESSION {
            return Ok(TurnReport::default());
        }
        Err(BackendError::ConversationLost("gone".to_owned()))
    }

    fn cancel_handle(&mut self, _: &str) -> Result<CancelHandle, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        Ok(())
    }
}

/// Saves a message of the chat, as the plugin does.
fn save(fx: &Fixture, blocks: &[(&str, &str)]) {
    let blocks: Vec<Value> = (0_u64..)
        .zip(blocks)
        .map(|(block, (kind, text))| {
            json!({ "writer": "a", "block": block, "kind": kind, "text": text })
        })
        .collect();
    fx.call("chat/save", &json!({ "blocks": blocks })).unwrap();
}

fn chat(fx: &Fixture) -> Chat {
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    fx.sup.chats.load(&key).unwrap()
}

/// Nothing goes to the AI again until the user said yes. Then the agent hears
/// the chat once, and the message that goes out again is not in it.
#[test]
fn a_lost_conversation_goes_on_only_after_a_yes() {
    let fx = fixture();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let slot = fx.attach_working_agent(Box::new(Forgetful(Arc::clone(&seen))));
    save(
        &fx,
        &[
            ("user", "first"),
            ("agent", "done"),
            ("user", "second"),
            ("user", "second"),
        ],
    );
    let second = json!({ "prompt": "second" });
    for _ in 0..2 {
        assert_eq!(fx.call("agent/prompt", &second), Err(CONVERSATION_LOST));
    }
    assert_eq!(seen.lock().unwrap().opened.len(), 0);

    fx.call("chat/start_over", &Value::Null).unwrap();
    assert_eq!(chat(&fx).session(), None);
    assert_eq!(slot.cancel.session(), NEW_SESSION, "a cancel reaches it");
    fx.call("agent/prompt", &second).unwrap();

    let seen = seen.lock().unwrap();
    let [opened] = seen.opened.as_slice() else {
        panic!("opened {} times", seen.opened.len());
    };
    assert_eq!(opened.resume_session_id, None);
    let told = opened.capsule_context.as_deref().unwrap();
    assert!(told.contains("was lost") && told.contains("done"), "{told}");
    assert!(!told.contains("second"), "{told}");
    let sessions: Vec<&str> = seen.prompted.iter().map(|p| &*p.session_id).collect();
    assert_eq!(sessions, ["s-1", "s-1", NEW_SESSION]);
    let chat = chat(&fx);
    assert_eq!(chat.session().as_deref(), Some(NEW_SESSION));
}

/// Without knowing what is a secret, nothing of the chat goes to an AI.
#[test]
fn the_new_conversation_hears_no_secret() {
    let fx = fixture();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let _slot = fx.attach_working_agent(Box::new(Forgetful(Arc::clone(&seen))));
    save(&fx, &[("user", "first"), ("tool", "it is plainwordsonly")]);
    let env = fx.repo.join(".env");
    fs::write(&env, "API_TOKEN=abc\n").unwrap();
    let refused = fx.call("chat/start_over", &Value::Null);
    assert_eq!(refused, Err(REVIEW_ERROR), "too short to look for");
    assert_eq!(seen.lock().unwrap().opened.len(), 0);

    fs::write(&env, "API_TOKEN=plainwordsonly\n").unwrap();
    fx.call("chat/start_over", &Value::Null).unwrap();
    let seen = seen.lock().unwrap();
    let told = seen.opened[0].capsule_context.as_deref().unwrap();
    assert!(told.contains("first"), "{told}");
    assert!(!told.contains("plainwordsonly"), "{told}");
}

/// The agent of a team closes after its turn, so its next start tells it.
#[test]
fn a_chat_whose_agent_ended_is_told_when_it_goes_on() {
    let fx = fixture();
    fx.call("chat/start_over", &Value::Null).unwrap();
    let chat = chat(&fx);
    assert_eq!(chat.why_unread, WhyUnread::Lost);
    assert_eq!(chat.session(), None);
}

#[test]
fn a_running_turn_keeps_its_conversation() {
    let fx = fixture();
    let slot = fx.attach_running_agent();
    let turn = slot.backend.lock().unwrap();
    let refused = fx.call("chat/start_over", &Value::Null);
    assert_eq!(refused, Err(INVALID_PARAMS));
    drop(turn);
    assert_eq!(slot.session(), "s-1");
    assert!(chat(&fx).has_session());
}

/// The team pauses and says whose chat asks. The agent keeps its task, and
/// goes on with the same message once the user said yes there.
#[test]
fn a_team_pauses_until_a_yes_in_the_chat() {
    const BRIEF: &str = "the brief";
    let fx = fixture();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let _slot = fx.attach_working_agent(Box::new(Forgetful(Arc::clone(&seen))));
    let plan = Plan::from_toml(include_str!("../../collective/src/plan/example.toml")).unwrap();
    let task = plan.tasks[0].id.clone();
    let new = NewGoal {
        repo_root: fx.repo.clone(),
        backend: "claude".to_owned(),
        team: Team::new(plan).unwrap(),
        max_tokens: None,
        area: None,
    };
    let goal = fx.sup.goals.add(new).unwrap();
    let start = |goal: &mut Goal| goal.team.start(&task, ID).is_ok();
    assert_eq!(fx.sup.goals.change(&goal, start), Some(true));
    let busy = fx.sup.life.enter(Kind::Turn).unwrap();
    fx.sup.work_on(&goal, &task, ID, BRIEF.to_owned(), busy);

    let paused = || {
        let look = |goal: &Goal| goal.team.paused().map(str::to_owned);
        fx.sup.goals.look(&goal, look).flatten()
    };
    wait_until(|| paused().is_some());
    let why = paused().unwrap();
    assert!(why.contains(ID) && why.contains("in its chat"), "{why}");
    assert_eq!(seen.lock().unwrap().opened.len(), 0);

    fx.call("chat/start_over", &Value::Null).unwrap();
    fx.sup.goals.change(&goal, |goal| goal.team.go_on());
    fx.sup.agents.changes().tell();
    wait_until(|| seen.lock().unwrap().prompted.len() > 1);
    let seen = seen.lock().unwrap();
    let again = &seen.prompted[1];
    assert_eq!(again.session_id, NEW_SESSION);
    assert!(again.prompt.ends_with(BRIEF), "{}", again.prompt);
}

fn wait_until(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < LONGEST, "it never happens");
        std::thread::sleep(Duration::from_millis(20));
    }
}
