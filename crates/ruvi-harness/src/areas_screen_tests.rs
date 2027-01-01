//! The screen against a fake Ruvi and a fake daemon.

use std::path::Path;

use ruvi_harnessd::config::TeamKeys;
use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;

use super::*;
use crate::areas_state::{NOT_YET, READING};
use crate::other_ruvis::OtherRuvis;
use crate::test_daemon::{Ruvi, fake};

const FLOW: u64 = 4;
const VIEW: u64 = 9;

fn answers() -> Vec<(&'static str, Value)> {
    let suggested = json!([
        { "name": "App", "paths": ["src/app", "src/config"] },
        { "name": "Host", "paths": ["src/host"] },
    ]);
    let confirmed = json!([
        { "id": "area-1", "name": "App", "paths": ["src/app", "src/config"], "place": 1 },
        { "id": "area-2", "name": "Host", "paths": ["src/host"], "place": 2 },
    ]);
    vec![
        ("team/areas", json!({ "areas": [] })),
        (
            "team/suggest_areas",
            json!({ "areas": suggested, "busy": [] }),
        ),
        (
            "team/count_files",
            json!({ "areas": [[2, 7], [1]], "none": 3 }),
        ),
        ("team/set_areas", json!({ "areas": confirmed })),
    ]
}

fn source(dir: &Path) -> Source {
    Source {
        root: "/p/demo".into(),
        socket: dir.join(DEFAULT_SOCKET_NAME).into(),
        keys: TeamKeys::default(),
        others: OtherRuvis::default(),
    }
}

struct Rig {
    screen: AreasScreen,
    ruvi: Ruvi,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        Self {
            screen: AreasScreen::default(),
            ruvi: Ruvi::new(),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn start(&self) -> tokio::task::JoinHandle<()> {
        let (screen, host) = (self.screen.clone(), self.ruvi.host.clone());
        let source = source(self.dir.path());
        tokio::spawn(async move { screen.open(&host, source, false).await })
    }

    /// Opens the screen on what the code suggests.
    async fn open(&mut self) -> Value {
        let opening = self.start();
        let told = self.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
        assert_eq!(told["message"], READING);
        let told = self.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
        assert_eq!(told["message"], "2 teams suggested");
        let flow = json!({ "flow": FLOW });
        let map = self.ruvi.take(methods::UI_FLOW_OPEN, &flow).await;
        opening.await.unwrap();
        map
    }

    /// Chooses `action` on a card.
    fn press(&self, node: &str, action: &str, text: &str) {
        let params = json!({ "flow": FLOW, "node": node, "action": action, "text": text });
        assert!(self.screen.action(&self.ruvi.host, &params));
    }

    /// Presses a key of the window.
    fn key(&self, action: &str, line: usize) {
        let params = json!({ "view": VIEW, "action": action, "line": line });
        assert!(self.screen.key(&self.ruvi.host, &params));
    }

    /// The card the map goes to.
    async fn goes_to(&mut self) -> Value {
        let mut focus = self.ruvi.take(methods::UI_FLOW_FOCUS, &Value::Null).await;
        focus["node"].take()
    }

    async fn update(&mut self) -> Value {
        self.ruvi.take(methods::UI_FLOW_UPDATE, &Value::Null).await
    }
}

fn titles(map: &Value) -> Vec<&str> {
    let nodes = map["nodes"].as_array().unwrap();
    nodes.iter().map(|n| n["title"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn nothing_counts_before_the_yes() {
    let mut rig = Rig::new();
    let asked = fake(rig.dir.path(), &answers());
    let map = rig.open().await;
    assert_eq!(titles(&map), ["demo", "App", "Host"]);
    assert_eq!(
        (&map["layout"], &map["active"]),
        (&json!("around"), &json!("team-1"))
    );

    rig.press("team-1", ACCEPT, "");
    let no = json!({ "choice": null });
    let question = rig.ruvi.take(methods::UI_CONFIRM, &no).await;
    assert_eq!(question["title"], "Use 2 teams in demo?");
    assert_eq!(question["cancelId"], NOT_YET);
    rig.press("team-1", ACCEPT, "");
    let yes = json!({ "choice": USE });
    let set = |asked: &Vec<String>| asked.iter().any(|method| method == "team/set_areas");
    assert!(!set(&asked.lock().unwrap()));
    let _ = rig.ruvi.take(methods::UI_CONFIRM, &yes).await;
    let map = rig.update().await;
    assert!(set(&asked.lock().unwrap()));
    assert_eq!(map["nodes"][1]["card"]["status"]["text"], "");
    assert_eq!(
        map["nodes"][0]["card"]["lines"][0][0]["text"],
        "2 teams in use"
    );

    rig.press("team-1", ACCEPT, "");
    let same = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(same["message"], "these teams are already in use");
}

#[tokio::test]
async fn enter_on_another_team_joins_them() {
    let mut rig = Rig::new();
    let _asked = fake(rig.dir.path(), &answers());
    let _ = rig.open().await;
    rig.press("team-2", JOIN, "");
    let map = rig.update().await;
    assert_eq!(map["summary"][0]["text"], "Join Host with which team?");
    rig.press("team-1", CANCEL, "");
    let map = rig.update().await;
    assert_eq!(map["summary"][0]["text"], "2 teams");

    rig.press("team-2", JOIN, "");
    let _ = rig.update().await;
    rig.press("team-1", PICK, "");
    let map = rig.update().await;
    assert_eq!(titles(&map), ["demo", "App"]);
    assert_eq!(rig.goes_to().await, "team-1");
    assert_eq!(map["summary"][1]["text"], "   Host is now in App");
    rig.press("team-1", UNDO, "");
    assert_eq!(titles(&rig.update().await), ["demo", "App", "Host"]);
}

#[tokio::test]
async fn a_narrow_window_cuts_the_start_of_a_path() {
    let long = "crates/ruvi-harness/src/windows";
    let mut answers = answers();
    answers[1].1["areas"][0]["paths"] = json!([long, "src/config"]);
    let mut rig = Rig::new();
    let _asked = fake(rig.dir.path(), &answers);
    let _ = rig.open().await;
    rig.press("team-1", OPEN, "");
    let view = json!({ "view": VIEW });
    let window = rig.ruvi.take(methods::UI_OPEN, &view).await;
    let paths = |window: &Value| window["lines"].to_string();
    assert!(paths(&window).contains(long));
    drop(rig.screen.turn.lock().await);
    let size = json!({ "view": VIEW, "cols": 30, "rows": 20 });
    rig.screen.resized(&rig.ruvi.host, &size);
    let window = rig.ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert!(paths(&window).contains("…"), "{window}");
    assert!(!paths(&window).contains(long), "{window}");
}

#[tokio::test]
async fn marked_paths_make_a_new_team() {
    let mut rig = Rig::new();
    let _asked = fake(rig.dir.path(), &answers());
    let _ = rig.open().await;
    rig.press("team-1", OPEN, "");
    let view = json!({ "view": VIEW });
    let window = rig.ruvi.take(methods::UI_OPEN, &view).await;
    assert_eq!(window["lines"][0][1]["text"], "src/config  ");
    drop(rig.screen.turn.lock().await);
    rig.key(MARK, 0);
    let window = rig.ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(window["lines"][0][0]["text"], "● ");
    rig.key(SPLIT, 1);
    let _ = rig.ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    let map = rig.update().await;
    assert_eq!(titles(&map), ["demo", "App", "Host", "Team 1"]);
    assert_eq!(rig.goes_to().await, "team-3");
    let has = &map["nodes"][3]["card"]["lines"][1][0]["text"];
    assert_eq!(
        has, "src/config",
        "the marked one, not the one of the cursor"
    );
    let gone = json!({ "view": VIEW, "action": MARK, "line": 0 });
    assert!(!rig.screen.key(&rig.ruvi.host, &gone));
}

#[tokio::test]
async fn what_the_daemon_refuses_never_shows() {
    let mut rig = Rig::new();
    let refuse = std::sync::atomic::AtomicBool::new(false);
    let answers: std::collections::HashMap<_, _> = answers().into_iter().collect();
    crate::test_daemon::serve(rig.dir.path().join(DEFAULT_SOCKET_NAME), move |request| {
        let method = request["method"].as_str().unwrap();
        let counted = method == "team/count_files";
        if counted && refuse.fetch_or(true, std::sync::atomic::Ordering::Relaxed) {
            let why = "two teams have the name `Host`";
            let error =
                json!({ "code": ruvi_plugin_sdk::protocol::INVALID_PARAMS, "message": why });
            return Some(json!({ "id": request["id"], "error": error }));
        }
        Some(json!({ "id": request["id"], "result": answers[method] }))
    });
    let _ = rig.open().await;
    rig.press("team-1", RENAME, "Host");
    let why = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(why["message"], "two teams have the name `Host`");
    rig.press("team-1", CANCEL, "");
    assert_eq!(titles(&rig.update().await), ["demo", "App", "Host"]);
}

#[tokio::test]
async fn closing_the_map_keeps_what_the_user_changed() {
    let mut rig = Rig::new();
    let _asked = fake(rig.dir.path(), &answers());
    let _ = rig.open().await;
    rig.press("team-1", RENAME, " Editor ");
    let _ = rig.update().await;
    let again = rig.start();
    let focus = rig.ruvi.take(methods::UI_FLOW_FOCUS, &Value::Null).await;
    assert_eq!(focus["flow"], FLOW, "it was still open");
    again.await.unwrap();

    rig.screen.flow_closed(&json!({ "flow": FLOW }));
    let late = json!({ "flow": FLOW, "node": "team-1", "action": REMOVE });
    assert!(!rig.screen.action(&rig.ruvi.host, &late));
    let again = rig.start();
    let flow = json!({ "flow": FLOW + 1 });
    let map = rig.ruvi.take(methods::UI_FLOW_OPEN, &flow).await;
    assert_eq!(titles(&map), ["demo", "Editor", "Host"]);
    again.await.unwrap();
}

#[tokio::test]
async fn without_a_daemon_the_user_reads_why() {
    let mut rig = Rig::new();
    let opening = rig.start();
    let why = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert!(why["message"].as_str().unwrap().contains("not running"));
    opening.await.unwrap();
    assert!(rig.ruvi.is_quiet());
}

#[tokio::test]
async fn closing_goes_back_to_the_map_only_when_it_came_from_there() {
    for from_map in [false, true] {
        let mut rig = Rig::new();
        let _asked = fake(rig.dir.path(), &answers());
        let (screen, host) = (rig.screen.clone(), rig.ruvi.host.clone());
        let source = source(rig.dir.path());
        let opening = tokio::spawn(async move { screen.open(&host, source, from_map).await });
        let _ = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
        let _ = rig.ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
        let flow = json!({ "flow": FLOW });
        let map = rig.ruvi.take(methods::UI_FLOW_OPEN, &flow).await;
        opening.await.unwrap();
        // `-` closes it too, only when the map is behind it.
        assert_eq!(map["back"], json!(from_map));
        assert!(!rig.screen.flow_closed(&json!({ "flow": FLOW + 1 })));
        assert_eq!(rig.screen.flow_closed(&flow), from_map);
    }
}

#[tokio::test]
async fn a_second_team_closes_the_window_of_the_first() {
    let mut rig = Rig::new();
    let _asked = fake(rig.dir.path(), &answers());
    rig.open().await;
    let first = json!({ "view": VIEW });
    rig.press("team-1", OPEN, "");
    rig.ruvi.take(methods::UI_OPEN, &first).await;
    drop(rig.screen.turn.lock().await);

    rig.press("team-2", OPEN, "");
    let second = json!({ "view": VIEW + 1 });
    let window = rig.ruvi.take(methods::UI_OPEN, &second).await;
    assert_eq!(window["title"], "Team Host");
    let closed = tokio::select! {
        _ = rig.screen.turn.lock() => panic!("the first window stays open"),
        closed = rig.ruvi.take(methods::UI_CLOSE, &Value::Null) => closed,
    };
    assert_eq!(closed, first);
}

#[path = "areas_screen_share_tests.rs"]
mod share;
