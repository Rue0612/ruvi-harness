//! When a kept turn goes: saved, too old, deleted with its chat, or cut by
//! the end of the daemon.

use super::*;
use crate::chats::turns::MAX_KEPT_TURNS;
use crate::lifetime::Leaving;
use crate::supervisor::RESTARTING;
use crate::supervisor_turns::end_of;

/// Questions that fill what is kept of them.
const MANY_ASKS: usize = 3000;

/// The daemon did nothing with it, and the client sends it again.
#[test]
fn a_message_a_restart_refused_is_not_kept() {
    let fx = fixture();
    let _script = agent(&fx);
    let _ruvi = fx.sup.life.attach().unwrap();
    assert!(fx.sup.life.retire(false));
    let sent = prompt(&fx);
    let answer = sent.result.join().unwrap();
    assert_eq!(answer["error"]["code"], RESTARTING);
    assert_eq!(watch(&fx).1, json!([]));
    assert_eq!(turn_files(&fx).len(), 0);
}

/// A restart that doesn't wait cuts the turn, and what it said stays.
#[test]
fn a_turn_a_restart_cut_ends_for_who_watches_and_for_who_comes_later() {
    let mut fx = fixture();
    let script = agent(&fx);
    let sent = ask(&fx, "agent/prompt", &SENT(), true);
    let key = sent.started();
    say(&script, "half");
    let (watched, _) = watch(&fx);
    watched.started();
    assert_eq!(watched.output(), "half");
    let sup = fx.sup.clone();
    let leaves = std::thread::spawn(move || sup.leave(Leaving::Retired));
    let until = std::time::Instant::now() + PATIENCE;
    while fx.sup.agents.get(&fx.repo, ID).is_some() {
        assert!(std::time::Instant::now() < until, "the turn is not cut");
        std::thread::yield_now();
    }
    // What a driver that is killed does.
    drop(script);
    assert!(watched.next(TURN_ENDED)["error"]["message"].is_string());
    leaves.join().unwrap();
    restart(&mut fx);
    let (watched, kept) = watch(&fx);
    assert_eq!(kept, json!([key]));
    watched.started();
    assert_eq!(watched.output(), "half");
    assert!(watched.next(TURN_ENDED)["error"].is_object());
}

/// One that is not kept has no number: who comes later is not told of it.
#[test]
fn a_question_too_many_to_keep_is_still_asked() {
    let fx = fixture();
    let script = agent(&fx);
    let sent = ask(&fx, "agent/prompt", &SENT(), true);
    for _ in 0..MANY_ASKS {
        assert_eq!(
            asks(&script).recv_timeout(PATIENCE),
            Ok(PermissionDecision::Deny)
        );
    }
    let (watched, _) = watch(&fx);
    watched.started();
    let decided = asks(&script);
    let (mut told, mut question) = (0, None);
    while question.is_none() {
        let (method, params) = watched.told.recv_timeout(PATIENCE).unwrap();
        told += usize::from(method == AGENT_ASKED);
        question = (method == AGENT_CONFIRM).then_some(params);
    }
    assert!((1..MANY_ASKS).contains(&told), "{told}");
    assert_eq!(question.unwrap()["ask"], Value::Null);
    watched.answers.send(json!({ "allow": true })).unwrap();
    assert_eq!(
        decided.recv_timeout(PATIENCE),
        Ok(PermissionDecision::Allow)
    );
    end(&script, sent);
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

/// Without it, a chat that opens later would call it a turn that failed.
#[test]
fn a_kept_turn_says_that_the_plan_cut_it() {
    let answer = json!({ "planIsOut": true, "report": { "stop_reason": "quota_exhausted" } });
    assert_eq!(end_of(&Ok(answer), true)["result"]["planIsOut"], true);
}
