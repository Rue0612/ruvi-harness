//! Tests for ending a backend while a turn holds its lock.

use std::process::Command;
use std::time::Instant;

use ruvi_harness_sandbox::ExecutionMode;

use super::*;
use crate::backend::driver::DriverBackend;
use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::backend::{BackendError, PromptRequest, TurnHooks};

/// Longest a stop may take: far below any turn's own limit.
const STOP_LIMIT: Duration = Duration::from_secs(10);
/// An agent that takes prompts and cancels but never answers.
const DEAF: &str = "exec sleep 600";
/// An agent that never answers, whose turn asks to run a tool.
const ASKING: &str = r#"read -r _
echo '{"jsonrpc":"2.0","id":"a","method":"driver/request_permission","params":{"tool":"Bash","summary":"ls","input":{}}}'
exec sleep 600"#;

/// Hooks of a user who sees each question and answers when told to.
struct SlowUser {
    asked: mpsc::Sender<()>,
    answer: mpsc::Receiver<PermissionDecision>,
}

impl TurnHooks for SlowUser {
    fn permission(&mut self, _: &PermissionRequest) -> PermissionDecision {
        self.asked.send(()).unwrap();
        self.answer.recv().unwrap_or(PermissionDecision::Deny)
    }
}

fn agent(script: &str) -> (SharedBackend, CancelHandle) {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    let mut backend = DriverBackend::from_command("fake", command);
    let cancel = backend.cancel_handle("s-1").unwrap();
    (Arc::new(Mutex::new(Box::new(backend))), cancel)
}

/// Runs a turn on its own thread and returns once it holds the lock.
fn start_turn(
    backend: &SharedBackend,
    prompt: String,
    mut user: SlowUser,
) -> thread::JoinHandle<Result<(), BackendError>> {
    let (locked, wait_locked) = mpsc::channel();
    let backend = Arc::clone(backend);
    let turn = thread::spawn(move || {
        let mut backend = backend.lock().unwrap();
        locked.send(()).unwrap();
        let request = PromptRequest {
            session_id: "s-1".to_owned(),
            prompt,
            mode: ExecutionMode::Build,
        };
        backend
            .send_prompt_hooked(&request, &mut user)
            .map(|_report| ())
    });
    wait_locked.recv().unwrap();
    turn
}

fn slow_user() -> (
    SlowUser,
    mpsc::Receiver<()>,
    mpsc::Sender<PermissionDecision>,
) {
    let (asked, wait_asked) = mpsc::channel();
    let (answer, wait_answer) = mpsc::channel();
    let user = SlowUser {
        asked,
        answer: wait_answer,
    };
    (user, wait_asked, answer)
}

/// Stops the agent and fails if that waits for the turn.
fn stop_in_time(backend: &SharedBackend, cancel: &CancelHandle) {
    let (backend, cancel) = (Arc::clone(backend), cancel.clone());
    let (done, ended) = mpsc::channel();
    let started = Instant::now();
    thread::spawn(move || {
        end_backend(&backend, &cancel);
        done.send(()).unwrap();
    });
    ended
        .recv_timeout(STOP_LIMIT)
        .unwrap_or_else(|_| panic!("still stopping after {:?}", started.elapsed()));
}

/// An agent that ignores the cancel is killed, which ends its turn.
#[test]
fn a_turn_that_ignores_the_cancel_is_killed() {
    let (backend, cancel) = agent(DEAF);
    let (user, _asked, _answer) = slow_user();
    let turn = start_turn(&backend, "hi".to_owned(), user);
    stop_in_time(&backend, &cancel);
    let err = turn.join().unwrap().unwrap_err();
    assert!(matches!(err, BackendError::AgentExited { .. }), "{err}");
}

/// A prompt larger than the pipe leaves the turn, and so the cancel, blocked
/// on an agent that reads nothing.
#[test]
fn an_agent_that_reads_nothing_is_killed() {
    const MORE_THAN_A_PIPE: usize = 2 * 1024 * 1024;
    let (backend, cancel) = agent(DEAF);
    let (user, _asked, _answer) = slow_user();
    let turn = start_turn(&backend, "x".repeat(MORE_THAN_A_PIPE), user);
    stop_in_time(&backend, &cancel);
    assert!(turn.join().unwrap().is_err());
}

/// A question nobody answered does not hold the stop, and a late yes finds
/// no agent.
#[test]
fn an_open_question_does_not_hold_the_stop() {
    let (backend, cancel) = agent(ASKING);
    let (user, asked, answer) = slow_user();
    let turn = start_turn(&backend, "hi".to_owned(), user);
    asked.recv_timeout(STOP_LIMIT).unwrap();
    stop_in_time(&backend, &cancel);
    answer.send(PermissionDecision::Allow).unwrap();
    assert!(turn.join().unwrap().is_err());
}
