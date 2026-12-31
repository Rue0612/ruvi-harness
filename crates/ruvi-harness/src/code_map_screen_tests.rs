//! The screen against a fake Ruvi and a fake daemon.

use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;

use super::*;
use crate::test_daemon::{Ruvi, fake, fake_calls, serve};

const FLOW: u64 = 4;

fn answers() -> Vec<(&'static str, Value)> {
    let part = |name: &str, changed: Value| {
        json!({
            "name": name, "about": null, "file": format!("src/{name}.rs"),
            "place": [0, 0], "needs": [], "changed": changed,
            "titles": [], "moreTitles": 0,
        })
    };
    let run = json!([{ "name": "run", "change": "changed" }]);
    let parts = [part("a", json!([])), part("b", run)];
    let map = json!({
        "commit": "c", "programs": [{ "folders": {}, "dir": "", "parts": parts }],
    });
    vec![("code/map", map), ("code/seen", json!({}))]
}

/// The screen open on `daemon`'s map.
async fn opened(dir: &Path) -> (CodeMapScreen, Ruvi) {
    let (screen, mut ruvi) = (CodeMapScreen::default(), Ruvi::new());
    let source = Source {
        root: "/p/demo".into(),
        socket: dir.join(DEFAULT_SOCKET_NAME).into(),
        keys: KeysConfig::default(),
    };
    let opening = {
        let (screen, host) = (screen.clone(), ruvi.host.clone());
        tokio::spawn(async move { screen.open(&host, source).await })
    };
    ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    ruvi.take(methods::UI_FLOW_OPEN, &json!({ "flow": FLOW }))
        .await;
    opening.await.unwrap();
    (screen, ruvi)
}

const WINDOW: u64 = 9;

/// Opens the window, and takes the way on its line with `text`.
async fn choose(screen: &CodeMapScreen, ruvi: &mut Ruvi, text: &str) {
    press(screen, ruvi, ORGANIZE);
    let opened = json!({ "view": WINDOW });
    let window = ruvi.take(methods::UI_OPEN, &opened).await;
    let mut lines = window["lines"].as_array().unwrap().iter();
    let line = lines.position(|line| line.to_string().contains(text));
    // Ruvi's answer has to reach the screen first.
    tokio::task::yield_now().await;
    let key = json!({ "view": WINDOW, "action": "choose", "line": line });
    while !screen.key(&ruvi.host, &key) {
        tokio::task::yield_now().await;
    }
    ruvi.take(methods::UI_UPDATE, &Value::Null).await;
}

fn press(screen: &CodeMapScreen, ruvi: &Ruvi, action: &str) {
    let params = json!({ "flow": FLOW, "node": "part-0", "action": action });
    assert!(screen.action(&ruvi.host, &params));
}

fn header(map: &Value) -> String {
    let runs = map["summary"].as_array().unwrap().iter();
    runs.map(|run| run["text"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn suggested_folders_are_the_users_only_after_a_yes() {
    let dir = tempfile::tempdir().unwrap();
    let mut answers = answers();
    let folders = json!({ "work": ["a", "b"] });
    let organized = json!({ "folders": folders, "by": "some-agent" });
    answers.push(("code/organize", organized));
    answers.push(("code/keep_folders", json!({})));
    let asked = fake_calls(dir.path(), &answers);
    let (screen, mut ruvi) = opened(dir.path()).await;

    choose(&screen, &mut ruvi, "no tokens").await;
    ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    let map = ruvi.take(methods::UI_FLOW_UPDATE, &Value::Null).await;
    assert_eq!(header(&map), "demo › 1 folder suggested by some-agent");
    assert_eq!(map["folders"], json!(["folder-0"]));

    press(&screen, &ruvi, BACK);
    let map = ruvi.take(methods::UI_FLOW_UPDATE, &Value::Null).await;
    assert_eq!(
        (header(&map), &map["folders"]),
        ("demo".to_owned(), &json!([]))
    );
    press(&screen, &ruvi, KEEP);
    assert_eq!(asked.lock().unwrap().len(), 2, "nothing is left to keep");

    choose(&screen, &mut ruvi, "an agent reads").await;
    ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    ruvi.take(methods::UI_FLOW_UPDATE, &Value::Null).await;
    press(&screen, &ruvi, KEEP);
    let map = ruvi.take(methods::UI_FLOW_UPDATE, &Value::Null).await;
    assert_eq!(
        (header(&map), &map["folders"]),
        ("demo".to_owned(), &json!(["folder-0"]))
    );
    let asked = asked.lock().unwrap();
    let params = json!({ "repoPath": "/p/demo", "dir": "", "folders": folders });
    assert_eq!(asked[3]["method"], "code/keep_folders");
    assert_eq!(asked[3]["params"], params);
    assert_eq!(asked[2]["params"]["how"], "jobs");
}

type Asked = Arc<Mutex<Vec<String>>>;

/// A daemon whose agent answers once it is told to, and what it was asked.
fn slow_agent(dir: &Path) -> (std::sync::mpsc::Sender<()>, Asked) {
    let (tell, told) = std::sync::mpsc::channel::<()>();
    let told = Mutex::new(told);
    let map = answers().remove(0).1;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    serve(dir.join(DEFAULT_SOCKET_NAME), move |request| {
        let method = request["method"].as_str().unwrap().to_owned();
        let result = match method.as_str() {
            "code/map" => map.clone(),
            "code/organize" => {
                told.lock().unwrap().recv().unwrap();
                json!({ "folders": { "work": ["a", "b"] }, "by": "some-agent" })
            }
            _ => json!({}),
        };
        seen.lock().unwrap().push(method);
        Some(json!({ "id": request["id"], "result": result }))
    });
    (tell, asked)
}

async fn until_asked(asked: &Asked, method: &str) {
    while !asked.lock().unwrap().iter().any(|one| one == method) {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn an_agent_whose_map_closes_is_stopped_with_its_window() {
    let dir = tempfile::tempdir().unwrap();
    let (tell, asked) = slow_agent(dir.path());
    let (screen, mut ruvi) = opened(dir.path()).await;
    choose(&screen, &mut ruvi, "an agent reads").await;
    screen.flow_closed(&ruvi.host, &json!({ "flow": FLOW }));
    let closed = ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed, json!({ "view": WINDOW }));
    until_asked(&asked, "code/organize_stop").await;
    until_asked(&asked, "code/seen").await;
    tell.send(()).unwrap();
    until_asked(&asked, "code/organize").await;
    assert!(ruvi.is_quiet());
}

#[tokio::test]
async fn an_agent_whose_window_closes_is_stopped_and_not_heard() {
    let dir = tempfile::tempdir().unwrap();
    let (tell, asked) = slow_agent(dir.path());
    let (screen, mut ruvi) = opened(dir.path()).await;
    choose(&screen, &mut ruvi, "an agent reads").await;
    screen.view_closed(&json!({ "view": WINDOW }));
    until_asked(&asked, "code/organize_stop").await;
    tell.send(()).unwrap();
    // The late answer changes nothing: the next call is another one's.
    press(&screen, &ruvi, NEXT);
    let next = ruvi.take(methods::UI_FLOW_UPDATE, &Value::Null).await;
    assert_eq!(next, json!({ "flow": FLOW, "active": "part-1" }));
    assert!(ruvi.is_quiet());
}

#[tokio::test]
async fn a_way_that_gives_nothing_new_says_so_in_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut answers = answers();
    answers.push(("code/organize", json!({ "folders": {}, "by": null })));
    fake(dir.path(), &answers);
    let (screen, mut ruvi) = opened(dir.path()).await;
    choose(&screen, &mut ruvi, "no tokens").await;
    let window = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert!(window.to_string().contains("like this already"), "{window}");
}

#[tokio::test]
async fn the_commit_counts_as_seen_only_once_the_map_closes() {
    let dir = tempfile::tempdir().unwrap();
    let asked = fake(dir.path(), &answers());
    let (screen, mut ruvi) = (CodeMapScreen::default(), Ruvi::new());
    let source = Source {
        root: "/p/demo".into(),
        socket: dir.path().join(DEFAULT_SOCKET_NAME).into(),
        keys: KeysConfig::default(),
    };
    let opening = {
        let (screen, host) = (screen.clone(), ruvi.host.clone());
        tokio::spawn(async move { screen.open(&host, source).await })
    };
    let told = ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(told["message"], READING);
    let flow = json!({ "flow": FLOW });
    let map = ruvi.take(methods::UI_FLOW_OPEN, &flow).await;
    opening.await.unwrap();
    assert_eq!(map["layout"], "modules");

    let press = |node: &str, action: &str| {
        let params = json!({ "flow": FLOW, "node": node, "action": action });
        assert!(screen.action(&ruvi.host, &params));
    };
    press("part-1", FILE);
    press("part-0", NEXT);
    let opened = ruvi.take(methods::EDITOR_OPEN, &Value::Null).await;
    assert_eq!(opened["path"], "/p/demo/src/b.rs");
    let next = ruvi.take(methods::UI_FLOW_UPDATE, &Value::Null).await;
    assert_eq!(next, json!({ "flow": FLOW, "active": "part-1" }));

    let other = json!({ "flow": FLOW + 1, "node": "part-0", "action": NEXT });
    assert!(!screen.action(&ruvi.host, &other));
    screen.flow_closed(&ruvi.host, &json!({ "flow": FLOW + 1 }));
    assert_eq!(*asked.lock().unwrap(), ["code/map"]);
    screen.flow_closed(&ruvi.host, &flow);
    while asked.lock().unwrap().len() < 2 {
        tokio::task::yield_now().await;
    }
    assert_eq!(asked.lock().unwrap()[1], "code/seen");
}

#[tokio::test]
async fn pressing_twice_opens_one_window() {
    let dir = tempfile::tempdir().unwrap();
    fake(dir.path(), &answers());
    let (screen, mut ruvi) = opened(dir.path()).await;
    press(&screen, &ruvi, ORGANIZE);
    press(&screen, &ruvi, ORGANIZE);
    press(&screen, &ruvi, NEXT);
    let window = json!({ "view": WINDOW });
    ruvi.take(methods::UI_OPEN, &window).await;
    ruvi.take(methods::UI_FLOW_UPDATE, &Value::Null).await;
    assert!(ruvi.is_quiet());
}
