//! How the daemon is started, stayed with and replaced, against a Ruvi and a
//! daemon that the test plays.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

use ruvi_harnessd::socket::DaemonSocket;

use super::*;
use crate::test_daemon::Ruvi;

/// Longest an answer may take on a busy machine.
const LONGEST: std::time::Duration = std::time::Duration::from_secs(10);
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(5);

/// What the played daemon was asked, and its attached connections.
#[derive(Clone, Default)]
struct Played {
    asked: Arc<Mutex<Vec<String>>>,
    attached: Arc<Mutex<Vec<UnixStream>>>,
    /// Answers `-32009` to work until it is cut.
    restarting: Arc<Mutex<bool>>,
    /// Refuses to be attached to until it is cut.
    leaving: Arc<Mutex<bool>>,
    /// The connections it refused.
    refused: Arc<Mutex<Vec<UnixStream>>>,
    status: Arc<Mutex<Value>>,
}

impl Played {
    fn serve(&self, socket: PathBuf) {
        let listener = DaemonSocket::bind(socket).unwrap();
        let played = self.clone();
        std::thread::spawn(move || {
            while let Ok(mut stream) = listener.accept() {
                let played = played.clone();
                std::thread::spawn(move || played.answer(&mut stream));
            }
        });
    }

    fn answer(&self, stream: &mut UnixStream) {
        let mut line = String::new();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        reader.read_line(&mut line).unwrap();
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            return;
        };
        let method = request["method"].as_str().unwrap().to_owned();
        let id = request["id"].clone();
        let mut answer = json!({ "id": id, "result": {} });
        match method.as_str() {
            "daemon/attach" if *self.leaving.lock().unwrap() => {
                let kept = stream.try_clone().unwrap();
                self.refused.lock().unwrap().push(kept);
                answer = json!({ "id": id, "error": { "code": -32009, "message": "restarting" } });
            }
            "daemon/attach" => self
                .attached
                .lock()
                .unwrap()
                .push(stream.try_clone().unwrap()),
            "daemon/status" => answer["result"] = self.status.lock().unwrap().clone(),
            "daemon/retire" => answer["result"] = json!({ "waitingFor": 2 }),
            "agent/prompt" if *self.restarting.lock().unwrap() => {
                answer = json!({ "id": id, "error": { "code": -32009, "message": "restarting" } });
            }
            _ => {}
        }
        self.asked.lock().unwrap().push(method);
        let _ = writeln!(stream, "{answer}");
    }

    fn cut(&self) {
        for streams in [&self.attached, &self.refused] {
            for stream in streams.lock().unwrap().drain(..) {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }

    fn was_asked(&self, method: &str) -> bool {
        self.asked().iter().any(|asked| asked == method)
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    socket: PathBuf,
    ruvi: Ruvi,
    daemon: Daemon,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    let ruvi = Ruvi::new();
    let daemon = Daemon::started_by(ruvi.host.clone(), Some(socket.clone()));
    Fx {
        _dir: dir,
        socket,
        ruvi,
        daemon,
    }
}

/// Makes one call off the test's own thread, as the plugin does.
fn call(daemon: &Daemon, method: &'static str) -> tokio::task::JoinHandle<Result<Value, String>> {
    let client = DaemonClient::new(daemon);
    tokio::task::spawn_blocking(move || {
        client
            .call(method, &Value::Null)
            .map_err(|err| err.to_string())
    })
}

const RUNNING: &str = "running";

fn answer(state: &str, update_pending: bool) -> Value {
    json!({ "state": state, "updatePending": update_pending })
}

#[tokio::test]
async fn the_first_call_asks_ruvi_to_start_the_daemon() {
    let mut fx = fx();
    let called = call(&fx.daemon, "agent/list");
    let asked = fx.ruvi.call().await;
    assert_eq!(asked["method"], "service/start");
    let played = Played::default();
    played.serve(fx.socket.clone());
    fx.ruvi.answer(&asked, &answer("started", false));
    called.await.unwrap().unwrap();
    assert!(played.asked().contains(&"agent/list".to_owned()));

    call(&fx.daemon, "agent/list").await.unwrap().unwrap();
    assert!(fx.ruvi.is_quiet(), "asked once");
}

#[tokio::test]
async fn a_failed_start_is_not_tried_again_until_the_user_does_something() {
    let mut fx = fx();
    let called = call(&fx.daemon, "agent/list");
    fx.ruvi.refuse("service/start").await;
    let why = called.await.unwrap().unwrap_err();
    assert!(why.contains(start::NOT_STARTED_HERE), "{why}");

    let again = call(&fx.daemon, "agent/list").await.unwrap();
    assert!(again.unwrap_err().contains(start::NOT_STARTED_HERE));
    assert!(fx.ruvi.is_quiet(), "not tried in a loop");

    fx.daemon.new_action();
    let called = call(&fx.daemon, "agent/list");
    fx.ruvi.refuse("service/start").await;
    called.await.unwrap().unwrap_err();
}

/// Then Ruvi tells the user what is missing, so it is asked anyway.
#[tokio::test]
async fn without_a_service_of_ruvi_nothing_is_looked_for() {
    let mut ruvi = Ruvi::new();
    let daemon = Daemon::started_by(ruvi.host.clone(), None);
    let called = call(&daemon, "agent/list");
    ruvi.refuse("service/start").await;
    let why = called.await.unwrap().unwrap_err();
    assert!(why.contains(start::NOT_STARTED_HERE), "{why}");

    let quiet = DaemonClient::new(&daemon).quiet();
    let asked = tokio::task::spawn_blocking(move || quiet.call("agent/list", &Value::Null));
    asked.await.unwrap().unwrap_err();
    assert!(ruvi.is_quiet());
}

#[tokio::test]
async fn what_runs_by_itself_never_starts_the_daemon() {
    let fx = fx();
    let client = DaemonClient::new(&fx.daemon).quiet();
    let passive = DaemonClient::new(fx.daemon.passive());
    tokio::task::spawn_blocking(move || {
        client.call("agent/list", &Value::Null).unwrap_err();
        passive.call("agent/list", &Value::Null).unwrap_err();
    })
    .await
    .unwrap();
    fx.daemon.attach();
    assert!(fx.ruvi.is_quiet());
}

#[tokio::test]
async fn work_refused_by_a_restart_is_sent_to_the_next_daemon() {
    let mut fx = fx();
    let played = Played::default();
    played.serve(fx.socket.clone());
    *played.restarting.lock().unwrap() = true;
    let called = call(&fx.daemon, "agent/prompt");
    fx.ruvi.take("service/start", &answer(RUNNING, false)).await;
    // Work looks first whether the daemon should be replaced.
    fx.ruvi.take("service/start", &answer(RUNNING, false)).await;
    // Both, as `cut` misses a connection the daemon has not taken yet.
    until(&played, |p| p.was_asked("daemon/attach")).await;
    until(&played, |p| p.was_asked("agent/prompt")).await;

    *played.restarting.lock().unwrap() = false;
    played.cut();
    fx.ruvi
        .take("service/start", &answer("started", false))
        .await;
    called.await.unwrap().unwrap();
    let prompts = played
        .asked()
        .iter()
        .filter(|m| *m == "agent/prompt")
        .count();
    assert_eq!(prompts, 2);
}

/// Waits until `played` is as `is` says: it takes each connection in a thread
/// of its own, which may be late on a busy machine.
async fn until(played: &Played, is: impl Fn(&Played) -> bool) {
    let waited = tokio::time::timeout(LONGEST, async {
        while !is(played) {
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    });
    waited.await.expect("the daemon was not asked");
}

/// Runs [`Daemon::check`], answering its `service/start`.
async fn check(fx: &mut Fx, update_pending: bool) -> tokio::task::JoinHandle<()> {
    let daemon = fx.daemon.clone();
    let checked = tokio::task::spawn_blocking(move || daemon.check());
    fx.ruvi
        .take("service/start", &answer(RUNNING, update_pending))
        .await;
    checked
}

const UPDATE: &str = "Update ready: the harness restarts once its work ends. \
                      :Harness restart stops the agents and does it now";

/// Why: Ruvi has the same word for an update and for a changed config.toml,
/// such as a new site.
#[tokio::test]
async fn a_changed_config_is_not_called_an_update() {
    let mut fx = fx();
    let played = Played::default();
    *played.status.lock().unwrap() = json!({ "configChanged": true });
    played.serve(fx.socket.clone());
    check(&mut fx, true).await.await.unwrap();
    let waiting = fx.ruvi.take("ui/notify", &Value::Null).await;
    let said = waiting["message"].as_str().unwrap();
    assert!(said.starts_with("config.toml changed: "), "{said}");
}

#[tokio::test]
async fn a_screen_that_opens_first_finds_the_update() {
    let mut fx = fx();
    let played = Played::default();
    *played.status.lock().unwrap() = json!({ "indexer": false, "retiring": false });
    played.serve(fx.socket.clone());

    check(&mut fx, true).await.await.unwrap();

    let missing = fx.ruvi.take("ui/notify", &Value::Null).await;
    assert!(missing["message"].as_str().unwrap().contains("ruvi --sync"));
    let waiting = fx.ruvi.take("ui/notify", &Value::Null).await;
    assert_eq!(waiting["message"], UPDATE);
    assert!(played.asked().contains(&"daemon/retire".to_owned()));
}

#[tokio::test]
async fn an_update_installed_later_is_found_too() {
    let mut fx = fx();
    let played = Played::default();
    played.serve(fx.socket.clone());
    check(&mut fx, false).await.await.unwrap();
    assert!(fx.ruvi.is_quiet(), "nothing to say");

    check(&mut fx, true).await.await.unwrap();

    let waiting = fx.ruvi.take("ui/notify", &Value::Null).await;
    assert_eq!(waiting["message"], UPDATE);
}

/// A window that opens while the daemon leaves attaches to the next one,
/// which would end under it otherwise. Work it sends meanwhile gets there.
#[tokio::test]
async fn a_window_that_opens_while_the_daemon_leaves_gets_the_next_one() {
    let mut fx = fx();
    let played = Played::default();
    played.serve(fx.socket.clone());
    *played.restarting.lock().unwrap() = true;
    *played.leaving.lock().unwrap() = true;
    fx.daemon.attach();
    let called = call(&fx.daemon, "agent/prompt");
    fx.ruvi.take("service/start", &answer(RUNNING, false)).await;
    fx.ruvi.take("service/start", &answer(RUNNING, false)).await;
    // Both, as `cut` misses a connection the daemon has not taken yet.
    until(&played, |p| p.was_asked("daemon/attach")).await;
    until(&played, |p| p.was_asked("agent/prompt")).await;

    *played.restarting.lock().unwrap() = false;
    *played.leaving.lock().unwrap() = false;
    played.cut();
    fx.ruvi
        .take("service/start", &answer("started", false))
        .await;
    let answered = tokio::time::timeout(LONGEST, called).await;
    answered
        .expect("the message waits forever")
        .unwrap()
        .unwrap();
    until(&played, |p| p.attached.lock().unwrap().len() == 1).await;
}
