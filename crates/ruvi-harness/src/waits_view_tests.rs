use std::time::Duration;

use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;
use serde_json::json;

use super::*;
use crate::agents_map_cards::Running;
use crate::test_daemon::{Ruvi, fake_calls};

const VIEW: u64 = 4;
/// The window draws well before this.
const SOON: Duration = Duration::from_secs(5);

/// Agents of a team that wait: each has one call.
fn listed(tasks: &[(&str, &str)]) -> Value {
    let task = |(agent, hash): &(&str, &str)| {
        json!({
            "id": format!("t-{agent}"), "goal": "g", "state": "needs_yes", "agent": agent,
            "asks": [{ "tool": "Bash", "summary": "ls", "input": "{}", "hash": hash, "reason": "Look." }],
        })
    };
    json!({ "agents": [], "seen": 1, "areas": [], "goals": [{
        "id": "g-1", "name": "Save", "repoRoot": "/p", "state": "running", "done": 0,
        "tasks": tasks.iter().map(task).collect::<Vec<_>>(),
    }] })
}

struct Rig {
    ruvi: Ruvi,
    view: WaitsView,
    waits: TeamWaits,
    questions: Questions,
    calls: Arc<Mutex<Vec<Value>>>,
    drawn: Value,
    dir: tempfile::TempDir,
}

impl Rig {
    /// The window, open on `tasks`, with a daemon that takes `answers`.
    async fn new(tasks: &[(&str, &str)], answers: &[(&str, Value)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let calls = fake_calls(dir.path(), answers);
        let mut ruvi = Ruvi::new();
        let (view, waits) = (WaitsView::default(), TeamWaits::default());
        waits.told(
            serde_json::from_value::<Running>(listed(tasks))
                .unwrap()
                .teams,
        );
        let chats = Chats::default();
        let questions = chats.questions.clone();
        let about = About {
            scope: Scope {
                root: "/p".into(),
                team: None,
            },
            name: "p".to_owned(),
            keys: KeysConfig::default(),
            waits: waits.clone(),
            chats,
            socket: dir.path().join(DEFAULT_SOCKET_NAME).into(),
        };
        let (opening, host) = (view.clone(), ruvi.host.clone());
        let opens = tokio::spawn(async move { opening.show(&host, about).await });
        let opened = json!({ "view": VIEW, "cols": 80 });
        ruvi.take(methods::UI_OPEN, &opened).await;
        let drawn = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
        opens.await.unwrap();
        Self {
            ruvi,
            view,
            waits,
            questions,
            calls,
            drawn,
            dir,
        }
    }

    fn id(&self, at: usize) -> String {
        self.drawn["cards"][at]["id"].as_str().unwrap().to_owned()
    }

    /// The card of the first question of a chat.
    fn questions_card(&self) -> String {
        let open = self.view.lock();
        open.as_ref().unwrap().all.requests[0].id.clone()
    }

    fn press(&self, action: &str, card: &str) -> Option<Pressed> {
        let key = json!({ "view": VIEW, "action": action, "line": 1, "card": card });
        self.view.key(&self.ruvi.host, &key)
    }

    async fn drawn(&mut self) -> Value {
        let drawn = self.ruvi.take(methods::UI_UPDATE, &Value::Null);
        tokio::time::timeout(SOON, drawn).await.unwrap()
    }

    /// Draws until `has` says that it is there.
    async fn until(&mut self, has: impl Fn(&str) -> bool) -> Value {
        loop {
            let drawn = self.drawn().await;
            if has(&drawn["lines"].to_string()) {
                return drawn;
            }
        }
    }

    fn sent(&self) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let answers = calls.iter().filter(|call| call["method"] != "agent/list");
        answers.map(|call| call["params"].clone()).collect()
    }
}

#[tokio::test]
async fn only_what_was_marked_goes_and_only_with_its_key() {
    let mut rig = Rig::new(
        &[("c-1", "h1"), ("c-2", "h2"), ("c-3", "h3")],
        &[
            ("team/allow", json!({})),
            ("agent/list", listed(&[("c-3", "h3")])),
        ],
    )
    .await;
    // Another window's key, and one that names no card.
    let other = json!({ "view": 9, "action": ALLOW, "card": rig.id(0) });
    assert!(rig.view.key(&rig.ruvi.host, &other).is_none());
    assert_eq!(rig.press(ALLOW, "gone"), Some(Pressed::Handled));
    assert_eq!(rig.press(SEND, &rig.id(0)), Some(Pressed::Handled));
    assert_eq!(rig.sent(), [] as [Value; 0]);

    rig.press(ALLOW, &rig.id(0));
    rig.until(|text| text.contains("1 of 3")).await;
    rig.press(DENY, &rig.id(1));
    rig.until(|text| text.contains("2 of 3")).await;
    assert_eq!(rig.sent(), [] as [Value; 0], "a mark sends nothing");

    rig.press(SEND, &rig.id(2));
    let left = rig
        .until(|text| text.contains("0 of 1") && !text.contains("c-2"))
        .await;
    assert_eq!(left["cards"].as_array().unwrap().len(), 1);
    assert_eq!(
        rig.sent(),
        [
            json!({ "goal": "g-1", "task": "t-c-1", "hash": "h1", "allow": true }),
            json!({ "goal": "g-1", "task": "t-c-2", "hash": "h2", "allow": false }),
        ]
    );
}

#[tokio::test]
async fn the_same_key_again_takes_the_mark_off() {
    let mut rig = Rig::new(&[("c-1", "h1")], &[]).await;
    rig.press(ALLOW, &rig.id(0));
    rig.until(|text| text.contains("1 of 1")).await;
    rig.press(DENY, &rig.id(0));
    rig.until(|text| text.contains("✗ Deny")).await;
    rig.press(DENY, &rig.id(0));
    rig.until(|text| text.contains("0 of 1")).await;
}

/// A call that changed is another request: the answer to the old one is gone.
#[tokio::test]
async fn a_mark_falls_with_its_request() {
    let mut rig = Rig::new(&[("c-1", "h1")], &[]).await;
    rig.press(ALLOW, &rig.id(0));
    rig.until(|text| text.contains("1 of 1")).await;
    let now = |hash: &str| {
        let listed = listed(&[("c-1", hash)]);
        serde_json::from_value::<Running>(listed).unwrap().teams
    };
    rig.waits.told(now("h9"));
    rig.until(|text| text.contains("0 of 1")).await;
    // Nor does it come back with the old one.
    rig.waits.told(now("h1"));
    rig.until(|text| text.contains("0 of 1")).await;
    rig.press(SEND, &rig.id(0));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(rig.sent(), [] as [Value; 0]);
}

#[tokio::test]
async fn one_that_fails_stays_with_the_reason() {
    let asks = [("c-1", "h1"), ("c-2", "h2")];
    let mut rig = Rig::new(&asks, &[("agent/list", listed(&asks))]).await;
    rig.press(ALLOW, &rig.id(0));
    rig.until(|text| text.contains("1 of 2")).await;
    rig.press(SEND, &rig.id(0));
    let drawn = rig.until(|text| text.contains("did not arrive")).await;
    assert!(drawn["lines"].to_string().contains("no team/allow here"));
    assert_eq!(drawn["cards"][0]["waits"], true);
}

#[tokio::test]
async fn one_too_long_to_show_is_never_marked_to_be_allowed() {
    let mut rig = Rig::new(&[("c-1", "h1")], &[]).await;
    let mut long = listed(&[("c-1", "h2")]);
    long["goals"][0]["tasks"][0]["asks"][0]["input"] = json!("x".repeat(100_000));
    let long = serde_json::from_value::<Running>(long).unwrap();
    rig.waits.told(long.teams);
    let drawn = rig.until(|text| text.contains("too long")).await;
    let id = drawn["cards"][0]["id"].as_str().unwrap().to_owned();
    rig.press(ALLOW, &id);
    let open = |view: &WaitsView| view.lock().as_ref().unwrap().answers.clone();
    assert_eq!(open(&rig.view), Answers::new());
    rig.press(DENY, &id);
    let denied = Answers::from([(id, Answer::Marked(Choice::Deny))]);
    assert_eq!(open(&rig.view), denied);
}

#[tokio::test]
async fn closing_it_forgets_the_marks_and_sends_nothing() {
    let mut rig = Rig::new(&[("c-1", "h1")], &[("team/allow", json!({}))]).await;
    rig.press(ALLOW, &rig.id(0));
    rig.until(|text| text.contains("1 of 1")).await;
    rig.view.closed(&rig.ruvi.host, &json!({ "view": VIEW }));
    let notice = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert!(
        notice["message"]
            .as_str()
            .unwrap()
            .contains("1 unsent mark"),
        "{notice}"
    );
    assert!(rig.press(SEND, &rig.id(0)).is_none());
    assert_eq!(rig.sent(), [] as [Value; 0]);
}

#[tokio::test]
async fn closing_with_no_marks_posts_no_notice() {
    let rig = Rig::new(&[("c-1", "h1")], &[]).await;
    rig.view.closed(&rig.ruvi.host, &json!({ "view": VIEW }));
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(rig.ruvi.is_quiet());
}

#[tokio::test]
async fn enter_with_marks_prompts_inline_before_opening() {
    let mut rig = Rig::new(
        &[("c-1", "h1"), ("c-2", "h2")],
        &[("team/allow", json!({}))],
    )
    .await;
    let id0 = rig.id(0);
    let id1 = rig.id(1);
    rig.press(ALLOW, &id0);
    rig.until(|text| text.contains("1 of 2")).await;

    // First <CR> stays open and shows inline warning.
    assert_eq!(rig.press(OPEN, &id1), Some(Pressed::Handled));
    let warned = rig
        .until(|text| text.contains("Discard 1 unsent mark and open this item?"))
        .await;
    assert!(warned["keys"].to_string().contains(CONFIRM));

    // Cancel clears the warning and keeps the mark.
    assert_eq!(rig.press(CANCEL, &id1), Some(Pressed::Handled));
    let kept = rig
        .until(|text| !text.contains("Discard 1 unsent mark") && text.contains("1 of 2"))
        .await;
    assert!(kept["keys"].to_string().contains("open (drops marks)"));

    // Press <CR> again, then confirm: closes window, forgets marks, sends nothing.
    assert_eq!(rig.press(OPEN, &id1), Some(Pressed::Handled));
    rig.until(|text| text.contains("Discard 1 unsent mark"))
        .await;
    let goes = rig.press(CONFIRM, &id1);
    assert_eq!(goes, Some(Pressed::Open(id1, Goes::Pending)));
    let closed = rig.ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], VIEW);
    assert_eq!(rig.sent(), [] as [Value; 0]);
}

#[tokio::test]
async fn marking_unmarking_or_sending_clears_pending_confirmation() {
    let mut rig = Rig::new(
        &[("c-1", "h1"), ("c-2", "h2")],
        &[
            ("team/allow", json!({})),
            ("agent/list", listed(&[("c-2", "h2")])),
        ],
    )
    .await;
    let id0 = rig.id(0);
    let id1 = rig.id(1);
    rig.press(ALLOW, &id0);
    rig.until(|text| text.contains("1 of 2")).await;

    // Marking another card clears the pending open warning.
    rig.press(OPEN, &id1);
    rig.until(|text| text.contains("Discard 1 unsent mark"))
        .await;
    rig.press(DENY, &id1);
    rig.until(|text| !text.contains("Discard") && text.contains("2 of 2"))
        .await;

    // Unmarking clears the pending warning.
    rig.press(OPEN, &id1);
    rig.until(|text| text.contains("Discard 2 unsent marks"))
        .await;
    rig.press(DENY, &id1);
    rig.until(|text| !text.contains("Discard") && text.contains("1 of 2"))
        .await;

    // Sending clears the pending warning and dispatches the marked answer.
    rig.press(OPEN, &id1);
    rig.until(|text| text.contains("Discard 1 unsent mark"))
        .await;
    rig.press(SEND, &id0);
    rig.until(|text| !text.contains("Discard") && text.contains("0 of 1") && !text.contains("c-1"))
        .await;
    assert_eq!(rig.sent().len(), 1);
}

#[tokio::test]
async fn switching_scope_with_marks_prompts_inline_before_replacing() {
    let mut rig = Rig::new(&[("c-1", "h1")], &[]).await;
    let id0 = rig.id(0);
    rig.press(ALLOW, &id0);
    rig.until(|text| text.contains("1 of 1")).await;

    let other_about = About {
        scope: Scope {
            root: "/p".into(),
            team: Some("core".to_owned()),
        },
        name: "Core".to_owned(),
        keys: KeysConfig::default(),
        waits: rig.waits.clone(),
        chats: Chats::default(),
        socket: rig.dir.path().join(DEFAULT_SOCKET_NAME).into(),
    };
    let (view, host, first_about) = (rig.view.clone(), rig.ruvi.host.clone(), other_about.clone());
    let switching = tokio::spawn(async move { view.show(&host, first_about).await });
    let warned = rig
        .until(|text| text.contains("Discard 1 unsent mark and switch to Core?"))
        .await;
    switching.await.unwrap();
    assert_eq!(warned["title"], "p: 1 needs you");

    // Canceling keeps the current scope and marks.
    assert_eq!(rig.press(CANCEL, &id0), Some(Pressed::Handled));
    let kept = rig
        .until(|text| !text.contains("Discard 1 unsent mark") && text.contains("1 of 1"))
        .await;
    assert_eq!(kept["title"], "p: 1 needs you");

    // Switching again and confirming drops the marks and switches scope.
    let (view, host) = (rig.view.clone(), rig.ruvi.host.clone());
    let switching = tokio::spawn(async move { view.show(&host, other_about).await });
    rig.until(|text| text.contains("Discard 1 unsent mark and switch to Core?"))
        .await;
    switching.await.unwrap();
    assert_eq!(rig.press(CONFIRM, &id0), Some(Pressed::Handled));
    let switched = rig
        .until(|text| text.contains("Nothing waits for you here."))
        .await;
    assert_eq!(switched["title"], "Core");
    assert_eq!(rig.sent(), [] as [Value; 0]);
}

#[tokio::test]
async fn enter_closes_it_and_says_where_to_go() {
    let mut rig = Rig::new(&[("c-1", "h1")], &[]).await;
    let id = rig.id(0);
    let goes = rig.press(OPEN, &id);
    assert_eq!(goes, Some(Pressed::Open(id.clone(), Goes::Pending)));
    let closed = rig.ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], VIEW);
    assert!(rig.press(OPEN, &id).is_none());
}

#[test]
fn only_a_ruvi_that_waits_for_the_reading_opens_it() {
    for (version, can) in [
        ("0.5.0", false),
        ("0.4.9", false),
        ("0.5.1", true),
        ("0.6.0", true),
        ("1.0.0", true),
        ("0.5.1-dev", false),
        ("new", false),
        ("", false),
    ] {
        assert_eq!(waits_for_reading(version), can, "{version}");
    }
}

/// The chat hears the answer itself: the daemon's answer goes the way that one
/// given in the chat does.
#[tokio::test]
async fn an_answer_to_an_open_chat_goes_to_the_chat() {
    let mut rig = Rig::new(
        &[("c-1", "h1")],
        &[("agent/list", listed(&[("c-1", "h1")]))],
    )
    .await;
    let (tx, answers) = std::sync::mpsc::channel();
    let call = json!({ "tool": "Bash", "summary": "ls", "input": "{}", "reason": "Look." });
    let until = Instant::now() + Duration::from_secs(280);
    let agent = ("/p".into(), "a-1".to_owned());
    let asked = rig.questions.call(agent.clone(), &call, until, tx);
    rig.drawn = rig.until(|text| text.contains("within 5 min")).await;

    let card = rig.id(0);
    rig.press(ALLOW, &card);
    rig.until(|text| text.contains("Not sent")).await;
    assert!(answers.try_recv().is_err(), "a mark sends nothing");
    rig.press(SEND, &card);
    rig.until(|text| !text.contains("a-1")).await;
    assert!(matches!(
        answers.try_recv(),
        Ok(crate::confirm::Heard::Elsewhere(true))
    ));
    assert_eq!(rig.sent(), [] as [Value; 0]);
    drop(asked);

    // A mark that wasn't sent goes with its question, and its key does
    // nothing to the next one, even for the same call.
    let (tx, answers) = std::sync::mpsc::channel();
    let asked = rig.questions.call(agent.clone(), &call, until, tx.clone());
    rig.drawn = rig.until(|text| text.contains("a-1")).await;
    let old = rig.id(0);
    rig.press(ALLOW, &old);
    rig.until(|text| text.contains("1 of 2")).await;
    drop(asked);
    let _next = rig.questions.call(agent.clone(), &call, until, tx);
    rig.until(|text| text.contains("0 of 2")).await;
    rig.press(ALLOW, &old);
    rig.press(SEND, &old);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(answers.try_recv().is_err());
    let opened = rig.press(OPEN, &rig.questions_card());
    assert!(matches!(opened, Some(Pressed::Open(_, Goes::Chat(to))) if to == agent));
}
