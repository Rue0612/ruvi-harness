//! Writing the command of a request from the window of everything that waits.

use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;
use serde_json::json;

use super::*;
use crate::agents_map_cards::Running;
use crate::test_daemon::{Ruvi, fake_calls};
use crate::waits_cards::Answers;

/// The window of everything, and the one where the command is written.
const ALL: u64 = 4;
const ONE: u64 = 5;
const COMMAND: &str = "./count.sh";

fn listed(request: Option<&str>, command: Option<&str>) -> Value {
    let one = |request: &str| {
        json!({ "id": "c-1", "repoRoot": "/p", "request": request, "why": "Count.",
            "command": command })
    };
    let access: Vec<_> = request.map(one).into_iter().collect();
    json!({ "agents": [], "seen": 1, "areas": [], "goals": [], "access": access })
}

fn running(listed: Value) -> Running {
    serde_json::from_value(listed).unwrap()
}

struct Rig {
    ruvi: Ruvi,
    view: WaitsView,
    waits: TeamWaits,
    chats: Chats,
    calls: Arc<Mutex<Vec<Value>>>,
    card: String,
    _dir: tempfile::TempDir,
}

impl Rig {
    async fn new(command: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let checked = json!({ "command": COMMAND, "seen": "abc", "changes": [] });
        let answers = [
            ("access/check", checked.clone()),
            ("access/changed", checked),
            ("access/answer", json!({})),
            ("agent/list", listed(None, None)),
        ];
        let calls = fake_calls(dir.path(), &answers);
        let (mut ruvi, view) = (Ruvi::new(), WaitsView::default());
        let (waits, chats) = (TeamWaits::default(), Chats::default());
        waits.told(running(listed(Some("r-1"), command)).teams);
        let about = About {
            scope: Scope {
                root: "/p".into(),
                team: None,
            },
            name: "p".to_owned(),
            keys: KeysConfig::default(),
            waits: waits.clone(),
            chats: chats.clone(),
            socket: dir.path().join(DEFAULT_SOCKET_NAME).into(),
        };
        let (opening, host) = (view.clone(), ruvi.host.clone());
        let opens = tokio::spawn(async move { opening.show(&host, about).await });
        ruvi.take(methods::UI_OPEN, &json!({ "view": ALL, "cols": 80 }))
            .await;
        let drawn = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
        opens.await.unwrap();
        Self {
            card: drawn["cards"][0]["id"].as_str().unwrap().to_owned(),
            ruvi,
            view,
            waits,
            chats,
            calls,
            _dir: dir,
        }
    }

    fn press(&self, action: &str) {
        let key = json!({ "view": ALL, "action": action, "line": 1, "card": self.card });
        assert_eq!(self.view.key(&self.ruvi.host, &key), Some(Pressed::Handled));
    }

    /// Presses a key of the window of the command.
    fn choose(&self, action: &str) {
        let key = json!({ "view": ONE, "action": action, "line": 0 });
        assert!(self.chats.access.key(&self.ruvi.host, &key));
    }

    async fn opened(&mut self) -> Value {
        self.until(methods::UI_OPEN, |_| true).await
    }

    /// Answers Ruvi's calls until one of `method` that `is` it.
    async fn until(&mut self, method: &str, is: impl Fn(&str) -> bool) -> Value {
        let calls = async {
            loop {
                let call = self.ruvi.call().await;
                let answer = json!({ "view": ONE });
                self.ruvi.answer(&call, &answer);
                if call["method"] == method && is(&call["params"].to_string()) {
                    return call["params"].clone();
                }
            }
        };
        let soon = std::time::Duration::from_secs(5);
        tokio::time::timeout(soon, calls).await.unwrap()
    }

    /// Writes the command, up to the page that asks to allow it.
    async fn write(&mut self) {
        self.press(WRITE);
        self.opened().await;
        let text = json!({ "view": ONE, "text": COMMAND });
        while !self.chats.access.submitted(&self.ruvi.host, &text) {
            tokio::task::yield_now().await;
        }
        self.until(methods::UI_UPDATE, |text| text.contains("Only this time"))
            .await;
    }

    /// Whether the key opens a window for the card.
    fn opens(&self, action: &str) -> bool {
        let open = self.view.lock();
        let wanted = open.as_ref().unwrap().wanted(&self.card, action);
        wanted.is_some()
    }

    fn mark(&self) -> Option<Answer> {
        let open = self.view.lock();
        open.as_ref().unwrap().answers.get(&self.card).cloned()
    }

    fn sent(&self) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let answers = calls
            .iter()
            .filter(|call| call["method"] == "access/answer");
        answers
            .map(|call| call["params"]["allow"].clone())
            .collect()
    }
}

#[tokio::test]
async fn a_command_written_is_a_mark_that_only_its_key_sends() {
    let mut rig = Rig::new(None).await;
    assert!(rig.opens(WRITE) && !rig.opens(CHANGE));
    rig.press(ALLOW);
    assert_eq!(rig.mark(), None, "nothing is written yet");
    rig.write().await;
    rig.choose("always");
    let drawn = rig
        .until(methods::UI_UPDATE, |text| text.contains("1 of 1"))
        .await;
    let drawn = drawn.to_string();
    assert!(drawn.contains("You wrote: ") && drawn.contains(COMMAND));
    assert!(drawn.contains("✓ Always in this project"));
    assert_eq!(rig.sent(), [] as [Value; 0], "a mark sends nothing");

    rig.press(SEND);
    rig.until(methods::UI_UPDATE, |text| text.contains("Nothing waits"))
        .await;
    let allow = json!({ "command": COMMAND, "seen": "abc", "always": true });
    assert_eq!(rig.sent(), [allow]);
}

#[tokio::test]
async fn leaving_the_command_keeps_what_was_marked() {
    let mut rig = Rig::new(None).await;
    rig.press(DENY);
    rig.write().await;
    rig.chats.access.closed(&json!({ "view": ONE }));
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert_eq!(rig.mark(), Some(Answer::Marked(Choice::Deny)));
    // A no in that window is a mark too, not the key that takes it off.
    rig.write().await;
    rig.choose("deny");
    rig.until(methods::UI_CLOSE, |_| true).await;
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert_eq!(rig.mark(), Some(Answer::Marked(Choice::Deny)));
    assert_eq!(rig.sent(), [] as [Value; 0]);
}

#[tokio::test]
async fn a_command_that_changed_opens_the_change() {
    let mut rig = Rig::new(Some(COMMAND)).await;
    assert!(!rig.opens(WRITE));
    rig.press(CHANGE);
    let opened = rig.opened().await;
    assert_eq!(opened.get("field"), None, "there is nothing to write");
    rig.until(methods::UI_UPDATE, |text| {
        text.contains("with this new file")
    })
    .await;
    rig.choose("once");
    rig.until(methods::UI_UPDATE, |text| text.contains("✓ Only this time"))
        .await;
    assert_eq!(rig.sent(), [] as [Value; 0]);
}

/// Another request of the same agent must not get what was written for one
/// that ended.
#[tokio::test]
async fn the_window_of_the_command_closes_with_its_request() {
    let mut rig = Rig::new(None).await;
    rig.write().await;
    rig.waits.told(running(listed(Some("r-2"), None)).teams);
    let closed = rig.until(methods::UI_CLOSE, |_| true).await;
    assert_eq!(closed["view"], ONE);
    let key = json!({ "view": ONE, "action": "once", "line": 0 });
    assert!(!rig.chats.access.key(&rig.ruvi.host, &key));
    let open = rig.view.lock().as_ref().unwrap().answers.clone();
    assert_eq!(open, Answers::new());
}
