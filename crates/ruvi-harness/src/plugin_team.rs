//! What the user does on the map of teams (harness decision `0039`). Each
//! one is a key of theirs: the daemon takes these calls only from its
//! socket, which no agent has.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::config::HarnessConfig;
use ruvi_plugin_sdk::protocol::{ConfirmChoice, Level, UiConfirmParams};
use serde_json::{Value, json};

use super::tabs::open_chat;
use super::{Plugin, show};
use crate::agents_map::{AgentsMap, Wish};
use crate::agents_map_cards::{MAX_TEXT, OPEN};
use crate::chat::{Chats, Start, Target};
use crate::confirm::choose;
use crate::host::Host;
use crate::outcome::Agent;
use crate::plan_text::{PLANS_DIR, PlanTexts};
use crate::team_list::{Task, TaskState, Teams};
use crate::team_map::OnTeam;
use crate::team_map_cards::{ACCEPT, DECIDE, GO_ON, PAUSE, READ, READ_ALL, RETRY, STOP};
use crate::team_map_drafts::{ASK, EDIT, PLAN, REFUSE, START, UNDO};

/// How long a question of the map waits for its answer.
const WAIT: Duration = Duration::from_secs(60 * 60);
/// What `Esc` answers to one.
const NOTHING: &str = "nothing";
/// Longest message of a question, in characters.
const MESSAGE_LIMIT: usize = 2000;

/// What a task needs to open the chats of its agents.
struct Doing {
    host: Host,
    chats: Chats,
    about: OnTeam,
    socket: PathBuf,
    start: Start,
    map: AgentsMap,
    texts: PlanTexts,
    /// Where the text of a plan is while the user edits it.
    texts_dir: PathBuf,
    config: Arc<HarnessConfig>,
}

/// A question whose first answer changes nothing.
fn question(title: &str, message: &str, choices: &[(&str, &str)]) -> UiConfirmParams {
    let choices = choices.iter().map(|(id, label)| ConfirmChoice {
        id: (*id).to_owned(),
        label: (*label).to_owned(),
        shortcut: None,
    });
    UiConfirmParams {
        title: cut_chars(title, MAX_TEXT),
        message: cut_chars(message, MESSAGE_LIMIT),
        choices: choices.collect(),
        cancel_id: Some(NOTHING.to_owned()),
        default_id: None,
        chat: None,
    }
}

/// Why each agent gave up on `task`, and which test judged them.
fn story(task: &Task) -> String {
    let why = |why: &str| match why {
        "same_failure" => "its test failed the same way too many times",
        "limit" => "it reached its token limit",
        "unsafe" => "its work could not be tested safely",
        "stopped" => "you stopped it",
        "asked_for_help" => "it asked for help",
        "refused_work" => "it can't build on work that you accepted",
        _ => "it ended before its work was done",
    };
    let mut text = format!("{}\n", task.goal);
    for closed in task.closed() {
        let _ = write!(text, "\n{}: {}", closed.agent, why(&closed.why));
    }
    if !task.test.is_empty() {
        let _ = write!(text, "\n\nTest: {}", task.test);
    }
    text
}

impl Doing {
    /// Calls the daemon, off the message loop.
    async fn call(&self, method: &'static str, params: Value) -> Result<Value, String> {
        let client = DaemonClient::new(&self.socket);
        let called = tokio::task::spawn_blocking(move || client.call(method, &params));
        let answer = called.await.map_err(|err| err.to_string())?;
        answer.map_err(|err| err.to_string())
    }

    /// The user's answer to `question`, if any.
    async fn ask(&self, question: UiConfirmParams) -> Option<String> {
        let (runtime, host) = (tokio::runtime::Handle::current(), self.host.clone());
        let asked = tokio::task::spawn_blocking(move || choose(&runtime, &host, &question, WAIT));
        asked.await.ok()?.ok()?.choice
    }

    async fn open(self, agent: Option<String>) {
        let Some(id) = agent else {
            return;
        };
        let target = Target {
            id,
            project_root: self.about.root,
            socket: self.socket,
        };
        open_chat(self.host, self.chats, target, self.start).await;
    }

    async fn run(self, Wish { action, text }: Wish) {
        let goal = json!({ "goal": self.about.goal });
        let task = self.about.task.clone();
        let task_id = task.as_ref().map(|task| task.id.clone());
        let on_task = json!({ "goal": self.about.goal, "task": task_id });
        let called = match action.as_str() {
            OPEN => return self.open(task.and_then(|task| task.agent)).await,
            DECIDE => match task {
                Some(task) => return self.decide(task, on_task).await,
                None => return,
            },
            ACCEPT => match task {
                Some(task) => return self.mark_done(task, on_task).await,
                None => return,
            },
            PLAN => return self.read_plan().await,
            START => return self.start_plan().await,
            REFUSE => return self.refuse_plan().await,
            EDIT => return self.edit_plan().await,
            ASK => return self.ask_for_changes(&text).await,
            UNDO => return self.undo_plan().await,
            STOP => {
                if !self.sure_to_stop().await {
                    return;
                }
                self.call("team/stop", goal).await
            }
            PAUSE => self.call("team/pause", goal).await,
            GO_ON => self.call("team/go_on", goal).await,
            READ => self.call("team/read", goal).await,
            READ_ALL => self.call("team/read", json!({})).await,
            RETRY => self.call("team/retry", on_task).await,
            _ => return,
        };
        self.tell(called).await;
    }

    async fn tell(&self, called: Result<Value, String>) {
        if let Err(problem) = called {
            show(&self.host, true, Level::Warn, problem).await;
        }
    }

    async fn sure_to_stop(&self) -> bool {
        let question = question(
            "Stop this goal?",
            &format!(
                "{}\n\nIts agents end, and no other opens. What they did stays in their chats.",
                self.about.name
            ),
            &[(NOTHING, "Not now"), (STOP, "Stop the goal")],
        );
        self.ask(question).await.as_deref() == Some(STOP)
    }

    /// Asks before a task counts as done with no review: its code stays out
    /// of the user's files, and the tasks after it start.
    async fn mark_done(self, task: Task, on_task: Value) {
        let question = question(
            &format!("Mark {} as done?", task.id),
            "Only what you accept in its review enters your files, so this adds no code. The \
             tasks after it can start.",
            &[
                (NOTHING, "Not now"),
                (OPEN, "Review its work"),
                (ACCEPT, "Mark it as done"),
            ],
        );
        match self.ask(question).await.as_deref() {
            Some(OPEN) => self.open(task.agent).await,
            Some(ACCEPT) => {
                let called = self.call("team/accept", on_task).await;
                self.tell(called).await;
            }
            _ => {}
        }
    }

    /// Asks what to do with a task that its agents gave up on.
    async fn decide(self, task: Task, on_task: Value) {
        let title = format!("{}: its agents gave up", task.id);
        let last = task.closed().last().map(|closed| closed.agent.clone());
        let mut choices = vec![(NOTHING, "Nothing now")];
        if last.is_some() {
            choices.push((OPEN, "Read what the last one did"));
        }
        choices.push((RETRY, "Try with a new agent"));
        let question = question(&title, &story(&task), &choices);
        match self.ask(question).await.as_deref() {
            Some(OPEN) => self.open(last).await,
            Some(RETRY) => {
                let called = self.call("team/retry", on_task).await;
                self.tell(called).await;
            }
            _ => {}
        }
    }
}

impl Plugin {
    /// Does what the user chose on a card of a team.
    pub(super) fn team_action(&self, about: OnTeam, wish: Wish) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let doing = Doing {
            host: self.host.clone(),
            chats: self.chats.clone(),
            socket: session.socket(),
            start: self.chat_start(),
            map: self.map.clone(),
            texts: self.texts.clone(),
            texts_dir: session.data_dir.join(PLANS_DIR),
            config: Arc::clone(&session.config),
            about,
        };
        tokio::spawn(doing.run(wish));
    }

    /// The user accepted all that `agent` did. When it did a task that waits
    /// for that, the task is done and the ones after it may start.
    pub(super) fn accepted(&self, (root, agent): Agent) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let (host, client) = (self.host.clone(), DaemonClient::new(session.socket()));
        tokio::spawn(async move {
            let told = tokio::task::spawn_blocking(move || accept_task(&client, &root, &agent));
            if let Ok(Err(problem)) = told.await {
                let message = format!("the task is not marked as accepted: {problem}");
                show(&host, true, Level::Warn, message).await;
            }
        });
    }
}

/// Accepts the task under review that `agent` of the project `root` did, if
/// it did one. Blocks on the daemon.
fn accept_task(client: &DaemonClient, root: &Path, agent: &str) -> Result<(), String> {
    let call = |method: &str, params: &Value| {
        let answer = client.call(method, params);
        answer.map_err(|err| err.to_string())
    };
    let listed = call("agent/list", &Value::Null)?;
    // An older daemon has no teams, and a chat of no team is the usual case.
    let teams: Teams = serde_json::from_value(listed).unwrap_or_default();
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    for goal in teams.goals.iter().filter(|goal| goal.repo_root == root) {
        let its = |task: &&Task| {
            task.state == TaskState::NeedsReview && task.agent.as_deref() == Some(agent)
        };
        if let Some(task) = goal.tasks.iter().find(its) {
            call("team/accept", &json!({ "goal": goal.id, "task": task.id }))?;
        }
    }
    Ok(())
}

#[path = "plugin_plan.rs"]
mod plan;

#[cfg(test)]
#[path = "plugin_team_tests.rs"]
mod tests;
