//! The real daemon process ends with agents at work (decision `0074`):
//! nothing an agent did or the user typed is lost.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ruvi_harnessd::client::{ClientError, DaemonClient};
use ruvi_harnessd::connection::MAX_DAEMON_LINE_BYTES;
use ruvi_harnessd::peer::AGENT_CONFIRM;
use ruvi_harnessd::supervisor::RESTARTING;
use serde_json::{Value, json};

use super::ruvi;
use super::saved_chats::{NOTE, REMEMBER_PROMPT};
use super::stop::{DEAF_PROMPT, LONG_COMMAND_PROMPT, RUNNING_FILE};
use super::team::{FAILED_PROMPT_START, FIRST, plan, project, task_now};
use super::{ASK_PROMPT, BACKEND, Fixture, STREAM_PROMPT, WAIT_PROMPT, extend};

/// Longest any step may take: a team's step builds.
const LONGEST: Duration = Duration::from_secs(180);
/// Long enough for a wrong end to show.
const WATCH: Duration = Duration::from_secs(2);
const LOOK_EVERY: Duration = Duration::from_millis(50);

type Answer = Result<Value, ClientError>;

/// The daemon's own process, with an open Ruvi.
struct Daemon {
    child: Child,
    client: DaemonClient,
    repo: PathBuf,
    /// Its connection is open for as long as this is there.
    _ruvi: mpsc::Sender<()>,
    _sockets: tempfile::TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < LONGEST, "{what}");
        thread::sleep(LOOK_EVERY);
    }
}

/// Keeps a connection open that attached, until the sender is dropped.
fn attach(client: &DaemonClient) -> mpsc::Sender<()> {
    use std::io::{BufReader, Write};
    use std::os::unix::net::UnixStream;

    use ruvi_harness_sandbox::bounded_line::{BoundedLine, read_bounded_line};

    let mut stream = UnixStream::connect(client.socket_path()).unwrap();
    writeln!(
        stream,
        r#"{{"jsonrpc":"2.0","id":1,"method":"daemon/attach"}}"#
    )
    .unwrap();
    let mut reader = BufReader::new(stream);
    let answer = read_bounded_line(&mut reader, MAX_DAEMON_LINE_BYTES).unwrap();
    assert!(matches!(answer, BoundedLine::Line(line) if line.contains("version")));
    let (open, closes) = mpsc::channel::<()>();
    thread::spawn(move || {
        let _ = closes.recv();
        drop(reader);
    });
    open
}

impl Daemon {
    /// Starts it on the data of `fx`, with these extra keys.
    fn start(fx: &Fixture, top: &Value) -> Self {
        let mut table =
            json!({ "agents": { BACKEND: fx.agent(&std::env::current_exe().unwrap()) } });
        extend(&mut table, top);
        let config = json!({ "plugin": { "ruvi-harness": { "config": table } } });
        let file = fx.data.with_file_name("config.toml");
        std::fs::write(&file, toml::to_string(&config).unwrap()).unwrap();
        let sockets = tempfile::tempdir().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ruvi-harnessd"));
        command
            .arg("--data-dir")
            .arg(&fx.data)
            .arg("--config")
            .arg(&file)
            .stdin(Stdio::null());
        let (child, windows) = ruvi::start(sockets.path(), &mut command);
        let client = DaemonClient::new(windows);
        wait_until("the daemon never answers", || {
            client.call("daemon/ping", &json!({})).ok()
        });
        Self {
            child,
            _ruvi: attach(&client),
            client,
            repo: fx.repo.clone(),
            _sockets: sockets,
        }
    }

    fn call(&self, method: &str, params: &Value) -> Answer {
        self.client.call(method, params)
    }

    fn agent(&self) -> Value {
        let start = json!({ "repoPath": self.repo, "backend": BACKEND });
        self.call("agent/start", &start).unwrap()["agent"].take()
    }

    fn on(&self, method: &str, agent: &Value, extra: &Value) -> Answer {
        let mut params = json!({ "repoPath": self.repo, "id": agent["id"] });
        extend(&mut params, extra);
        self.call(method, &params)
    }

    /// Sends `prompt` and answers what the agent asks with `answer`.
    fn prompt(
        &self,
        agent: &Value,
        prompt: &str,
        mut answer: impl FnMut() -> bool + Send + 'static,
    ) -> JoinHandle<Answer> {
        let params =
            json!({ "repoPath": self.repo, "id": agent["id"], "prompt": prompt, "confirm": true });
        let client = self.client.clone();
        thread::spawn(move || {
            client.call_answering("agent/prompt", &params, &mut |method, _| {
                assert_eq!(method, AGENT_CONFIRM);
                Ok(json!({ "allow": answer() }))
            })
        })
    }

    /// Waits until `agent` is in `state`.
    fn wait_for_agent(&self, agent: &Value, state: &str) {
        wait_until(state, || {
            let list = self.call("agent/list", &json!({})).unwrap();
            let mut agents = list["agents"].as_array().unwrap().iter();
            let its = agents.find(|its| its["id"] == agent["id"])?;
            (its["state"] == state).then_some(())
        });
    }

    fn wait_for_goal(&self, what: &str, right: impl Fn(&Value) -> bool) -> Value {
        wait_until(what, || {
            let goal = self.call("agent/list", &json!({})).unwrap()["goals"][0].take();
            right(&goal).then_some(goal)
        })
    }

    fn retire(&self, now: bool) -> Value {
        let answer = self.call("daemon/retire", &json!({ "now": now })).unwrap();
        answer["waitingFor"].clone()
    }

    fn stays(&mut self) {
        thread::sleep(WATCH);
        assert_eq!(self.child.try_wait().unwrap(), None, "it left too soon");
    }

    fn ends(&mut self) {
        let status = wait_until("the daemon still runs", || self.child.try_wait().unwrap());
        assert!(status.success());
    }
}

fn is_restarting(answer: &Answer) -> bool {
    matches!(answer, Err(ClientError::DaemonError { code, .. }) if *code == RESTARTING)
}

/// The turn that runs ends by itself. The message queued behind it and the
/// one sent later were not read, and their sender hears that.
pub fn a_retire_waits_for_the_turn_and_loses_no_message() {
    let fx = Fixture::new();
    let mut daemon = Daemon::start(&fx, &json!({}));
    let agent = daemon.agent();
    let first = daemon.on(
        "agent/prompt",
        &agent,
        &json!({ "prompt": REMEMBER_PROMPT }),
    );
    first.unwrap();
    let running = daemon.prompt(&agent, WAIT_PROMPT, || false);
    daemon.wait_for_agent(&agent, "working");
    let queued = daemon.prompt(&agent, STREAM_PROMPT, || false);
    thread::sleep(WATCH);

    assert_eq!(daemon.retire(false), 2);
    let late = daemon.on("agent/prompt", &agent, &json!({ "prompt": STREAM_PROMPT }));
    assert!(is_restarting(&late), "{late:?}");
    let block = json!({ "blocks": [] });
    daemon.on("chat/save", &agent, &block).unwrap();
    daemon.stays();
    daemon.on("agent/cancel", &agent, &json!({})).unwrap();
    let ended = running.join().unwrap().unwrap();
    assert_eq!(ended["report"]["stop_reason"], "cancelled");
    let queued = queued.join().unwrap();
    assert!(is_restarting(&queued), "{queued:?}");
    daemon.ends();

    let next = Daemon::start(&fx, &json!({}));
    next.on("chat/continue", &agent, &json!({})).unwrap();
    let again = next.on(
        "agent/prompt",
        &agent,
        &json!({ "prompt": REMEMBER_PROMPT }),
    );
    let text = again.unwrap()["text"].take();
    let seen: Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
    assert_eq!(seen["memory"], NOTE, "the agent knows what it did");
    println!("test a_retire_waits_for_the_turn_and_loses_no_message ... ok");
}

/// The user can still answer, and the agent hears it.
pub fn a_retire_waits_for_the_answer_to_a_question() {
    let fx = Fixture::new();
    let mut daemon = Daemon::start(&fx, &json!({}));
    let agent = daemon.agent();
    let (answer, answers) = mpsc::channel();
    let asking = daemon.prompt(&agent, ASK_PROMPT, move || answers.recv().unwrap());
    daemon.wait_for_agent(&agent, "waiting");
    assert_eq!(daemon.retire(false), 1);
    daemon.stays();
    answer.send(true).unwrap();
    assert_eq!(asking.join().unwrap().unwrap()["text"], "decision=allow");
    daemon.ends();
    println!("test a_retire_waits_for_the_answer_to_a_question ... ok");
}

/// A command, or an agent that hangs, keeps the retire waiting until the user
/// has enough.
pub fn a_restart_now_cuts_what_hangs() {
    for prompt in [LONG_COMMAND_PROMPT, DEAF_PROMPT] {
        let fx = Fixture::new();
        let mut daemon = Daemon::start(&fx, &json!({}));
        let agent = daemon.agent();
        let running = daemon.prompt(&agent, prompt, || true);
        daemon.wait_for_agent(&agent, "working");
        if prompt == LONG_COMMAND_PROMPT {
            let file = PathBuf::from(agent["worktree"].as_str().unwrap()).join(RUNNING_FILE);
            wait_until("the command never ran", || file.exists().then_some(()));
        }
        assert_eq!(daemon.retire(false), 1);
        daemon.stays();
        daemon.retire(true);
        daemon.ends();
        // The agent may still report that its command was killed.
        let ended = running.join().unwrap();
        let heard = matches!(ended, Ok(_) | Err(ClientError::DaemonError { .. }));
        assert!(heard, "the client hears how the turn ended: {ended:?}");
        let next = Daemon::start(&fx, &json!({}));
        next.on("chat/continue", &agent, &json!({})).unwrap();
    }
    println!("test a_restart_now_cuts_what_hangs ... ok");
}

/// After a retire the same agent goes on by itself, and hears what it was to
/// hear next. After a stop the team waits for the user.
pub fn a_team_goes_on_by_itself_only_after_a_retire() {
    let fx = project();
    let one = json!({ "max_global_agents": 1 });
    let mut daemon = Daemon::start(&fx, &one);
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan() });
    daemon.call("team/start", &start).unwrap();
    let working = |goal: &Value| task_now(goal, FIRST)["state"] == "working";
    let goal = daemon.wait_for_goal("nobody works", working);
    let agent = task_now(&goal, FIRST)["agent"].clone();
    daemon.retire(false);
    // The turn ends and its test fails, which counts, and no more starts.
    daemon.ends();

    let mut next = Daemon::start(&fx, &one);
    let goal = next.wait_for_goal("the task is not done", |goal| {
        assert_eq!(goal["paused"], Value::Null, "{goal}");
        task_now(goal, FIRST)["state"] == "needs_review"
    });
    let first = task_now(&goal, FIRST);
    assert_eq!((&first["agent"], &first["closed"]), (&agent, &json!([])));
    let its = next.on("worktree/get", &json!({ "id": agent }), &json!({}));
    let worktree = its.unwrap()["worktree"]["path"].take();
    let told = PathBuf::from(worktree.as_str().unwrap()).join("told");
    let told = std::fs::read_to_string(told).unwrap();
    assert!(told.starts_with(FAILED_PROMPT_START), "{told}");

    next.call("daemon/stop", &json!({})).unwrap();
    next.ends();
    let last = Daemon::start(&fx, &one);
    let goal = last.wait_for_goal("no goal", |goal| *goal != Value::Null);
    assert_eq!(goal["state"], "paused");
    for task in goal["tasks"].as_array().unwrap() {
        assert_eq!(
            task["closed"],
            json!([]),
            "a stop is nobody's fault: {task}"
        );
    }
    last.call("team/stop", &json!({ "goal": "goal-1" }))
        .unwrap();
    println!("test a_team_goes_on_by_itself_only_after_a_retire ... ok");
}
